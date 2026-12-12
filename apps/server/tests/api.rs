//! End-to-end API tests against the real router and an in-memory database.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use scormcraft_server::{app, AppState, Config, Outbox, Rate};
use scormcraft_store::{Database, LocalBlobStore};
use serde_json::{json, Value};
use tower::ServiceExt;

struct Client {
    app: Router,
    _media: tempfile::TempDir,
}

struct Res {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Value,
    bytes: Vec<u8>,
}

impl Client {
    async fn new() -> Self {
        Self::with(Config::default()).await
    }

    async fn with(config: Config) -> Self {
        // These tests sign up many accounts; the closed default has its own
        // tests (tests/hardening.rs).
        let config = Config { signup: scormcraft_server::Signup::Open, ..config };
        let db = Database::in_memory().await.unwrap();
        let media = tempfile::tempdir().unwrap();
        let state = AppState::new(db, Arc::new(LocalBlobStore::new(media.path())), config).with_builtin_packs(vec![]);
        Self { app: app(state), _media: media }
    }

    /// A client whose server "sends" email into the returned outbox.
    async fn with_mail(config: Config) -> (Self, Outbox) {
        let config = Config { signup: scormcraft_server::Signup::Open, ..config };
        let db = Database::in_memory().await.unwrap();
        let media = tempfile::tempdir().unwrap();
        let (state, outbox) =
            AppState::new(db, Arc::new(LocalBlobStore::new(media.path())), config).with_builtin_packs(vec![]).with_outbox();
        (Self { app: app(state), _media: media }, outbox)
    }

    async fn send(&self, req: Request<Body>) -> Res {
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Res { status, headers, body, bytes }
    }

    async fn json(&self, method: &str, uri: &str, token: Option<&str>, body: Value) -> Res {
        let mut req = Request::builder().method(method).uri(uri).header("content-type", "application/json");
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        self.send(req.body(Body::from(body.to_string())).unwrap()).await
    }

    async fn get(&self, uri: &str, token: &str) -> Res {
        let req = Request::get(uri).header("authorization", format!("Bearer {token}"));
        self.send(req.body(Body::empty()).unwrap()).await
    }

    /// Sign up and return (token, tenant id).
    async fn signup(&self, email: &str, org: &str) -> (String, String) {
        let r = self
            .json(
                "POST",
                "/api/v1/auth/signup",
                None,
                json!({ "email": email, "password": "correct horse battery", "name": "Ada", "organization": org }),
            )
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
        (r.body["token"].as_str().unwrap().to_owned(), r.body["me"]["tenants"][0]["id"].as_str().unwrap().to_owned())
    }
}

fn id(n: u32) -> String {
    format!("{n:08x}-0000-4000-8000-000000000000")
}

/// The token in an invitation's link (`…/invite#<token>`).
fn invite_token(sent: &Res) -> String {
    sent.body["link"].as_str().expect("an invitation link").split_once('#').expect("a token after #").1.to_owned()
}

/// `who`, signed in as `email`, joins tenant `t` as `role`: invited by `by`,
/// then opening the link.
async fn join(c: &Client, by: &str, t: &str, email: &str, role: &str, who: &str) {
    let sent = c.json("POST", &format!("/api/v1/tenants/{t}/members"), Some(by), json!({ "email": email, "role": role })).await;
    assert_eq!(sent.status, StatusCode::CREATED, "{:?}", sent.body);
    let r = c.json("POST", "/api/v1/invitations/accept", Some(who), json!({ "token": invite_token(&sent) })).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
}

fn course() -> Value {
    json!({
        "id": id(1),
        "metadata": { "title": { "en": "Safety 101" } },
        "scenes": [{ "id": id(2), "name": "Intro", "slides": [
            { "id": id(3), "name": "Welcome", "type": "content" }
        ]}]
    })
}

#[tokio::test]
async fn signup_with_a_blank_organization_does_not_burn_the_email() {
    let c = Client::new().await;
    let body = |org: &str| json!({ "email": "ada@example.com", "password": "correct horse battery", "name": "A", "organization": org });
    let bad = c.json("POST", "/api/v1/auth/signup", None, body("   ")).await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bad.body["issues"][0]["path"], "/organization");
    // The same email can still sign up with a valid organization.
    let ok = c.json("POST", "/api/v1/auth/signup", None, body("Acme")).await;
    assert_eq!(ok.status, StatusCode::CREATED);
}

#[tokio::test]
async fn signup_login_and_me() {
    let c = Client::new().await;
    let (token, _) = c.signup("ada@example.com", "Acme Training").await;

    let me = c.get("/api/v1/me", &token).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.body["tenants"][0]["slug"], "acme-training");
    assert_eq!(me.body["tenants"][0]["role"], "owner");

    let bad = c.json("POST", "/api/v1/auth/login", None, json!({ "email": "ada@example.com", "password": "nope nope nope" })).await;
    assert_eq!(bad.status, StatusCode::UNAUTHORIZED);
    let unknown = c.json("POST", "/api/v1/auth/login", None, json!({ "email": "who@example.com", "password": "whatever123" })).await;
    assert_eq!(unknown.status, StatusCode::UNAUTHORIZED);

    let ok = c.json("POST", "/api/v1/auth/login", None, json!({ "email": "ADA@example.com", "password": "correct horse battery" })).await;
    assert_eq!(ok.status, StatusCode::OK);
    let cookie = ok.headers["set-cookie"].to_str().unwrap();
    assert!(cookie.starts_with("scormcraft_session=") && cookie.contains("HttpOnly"));

    let dup = c
        .json("POST", "/api/v1/auth/signup", None, json!({ "email": "ada@example.com", "password": "correct horse battery", "name": "A", "organization": "X" }))
        .await;
    assert_eq!(dup.status, StatusCode::CONFLICT);
    let weak = c
        .json("POST", "/api/v1/auth/signup", None, json!({ "email": "b@example.com", "password": "short", "name": "B", "organization": "X" }))
        .await;
    assert_eq!(weak.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(weak.body["issues"][0]["path"], "/password");

    let out = c.json("POST", "/api/v1/auth/logout", Some(&token), json!({})).await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    assert_eq!(c.get("/api/v1/me", &token).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn people_change_their_own_name_email_and_password() {
    let c = Client::new().await;
    let (token, _) = c.signup("ada@example.com", "Acme").await;
    c.signup("bob@example.com", "Bobco").await;
    let login = |email: &'static str, password: &'static str| c.json("POST", "/api/v1/auth/login", None, json!({ "email": email, "password": password }));
    let other = login("ada@example.com", "correct horse battery").await.body["token"].as_str().unwrap().to_owned();

    // A name needs no password.
    let r = c.json("PATCH", "/api/v1/me", Some(&token), json!({ "name": "Ada Lovelace" })).await;
    assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    assert_eq!(r.body["user"]["name"], "Ada Lovelace");
    assert_eq!(r.body["tenants"][0]["role"], "owner");

    // An email does: without it, or wrong, the field says so (not a 401).
    let r = c.json("PATCH", "/api/v1/me", Some(&token), json!({ "email": "ada@analytical.org" })).await;
    assert_eq!((r.status, r.body["issues"][0]["path"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("/currentPassword")));
    let r = c.json("PATCH", "/api/v1/me", Some(&token), json!({ "email": "ada@analytical.org", "currentPassword": "wrong wrong wrong" })).await;
    assert_eq!((r.status, r.body["issues"][0]["path"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("/currentPassword")));
    let r = c.json("PATCH", "/api/v1/me", Some(&token), json!({ "email": "bob@example.com", "currentPassword": "correct horse battery" })).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    let r = c.json("PATCH", "/api/v1/me", Some(&token), json!({ "email": "Ada@Analytical.org", "currentPassword": "correct horse battery" })).await;
    assert_eq!((r.status, r.body["user"]["email"].as_str()), (StatusCode::OK, Some("ada@analytical.org")));
    // The same email again isn't a change, so needs nothing.
    let r = c.json("PATCH", "/api/v1/me", Some(&token), json!({ "email": "ada@analytical.org" })).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(login("ada@analytical.org", "correct horse battery").await.status, StatusCode::OK);

    // A new password: this session stays, the others end.
    let change = |current: &'static str, new: &'static str| {
        c.json("POST", "/api/v1/me/password", Some(&token), json!({ "currentPassword": current, "newPassword": new }))
    };
    let r = change("wrong wrong wrong", "a brand new passphrase").await;
    assert_eq!((r.status, r.body["issues"][0]["path"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("/currentPassword")));
    let r = change("correct horse battery", "short").await;
    assert_eq!((r.status, r.body["issues"][0]["path"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("/newPassword")));
    assert_eq!(change("correct horse battery", "a brand new passphrase").await.status, StatusCode::NO_CONTENT);
    assert_eq!(c.get("/api/v1/me", &token).await.status, StatusCode::OK);
    assert_eq!(c.get("/api/v1/me", &other).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(login("ada@analytical.org", "correct horse battery").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(login("ada@analytical.org", "a brand new passphrase").await.status, StatusCode::OK);
}

#[tokio::test]
async fn course_crud_revisions_and_conflicts() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let base = format!("/api/v1/tenants/{t}/courses");

    let created = c.json("POST", &base, Some(&token), course()).await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    assert_eq!(created.body["revision"], 1);

    let list = c.get(&base, &token).await;
    assert_eq!(list.body["items"][0]["title"], "Safety 101");
    assert_eq!(list.body["items"][0]["slideCount"], 1);

    let mut edited = course();
    edited["metadata"]["title"]["en"] = json!("Safety 102");
    let saved = c.json("PUT", &format!("{base}/{}", id(1)), Some(&token), json!({ "revision": 1, "course": edited })).await;
    assert_eq!(saved.status, StatusCode::OK);
    assert_eq!(saved.body["revision"], 2);

    let stale = c.json("PUT", &format!("{base}/{}", id(1)), Some(&token), json!({ "revision": 1, "course": course() })).await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.body["currentRevision"], 2);

    let revs = c.get(&format!("{base}/{}/revisions", id(1)), &token).await;
    assert_eq!(revs.body["items"].as_array().unwrap().len(), 2);
    let v1 = c.get(&format!("{base}/{}/revisions/1", id(1)), &token).await;
    assert_eq!(v1.body["metadata"]["title"]["en"], "Safety 101");

    let slides = c.get(&format!("{base}/{}/slides", id(1)), &token).await;
    assert_eq!(slides.body["items"][0]["name"], "Welcome");

    let mut broken = course();
    broken["scenes"][0]["slides"] = json!([]);
    let invalid = c.json("PUT", &format!("{base}/{}", id(1)), Some(&token), json!({ "revision": 2, "course": broken })).await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(invalid.body["issues"][0]["path"], "/scenes/0/slides");

    let deleted = c.json("DELETE", &format!("{base}/{}", id(1)), Some(&token), json!(null)).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert_eq!(c.get(&format!("{base}/{}", id(1)), &token).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_course_cover_is_its_first_slide_alone() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let mut two = course();
    two["scenes"][0]["slides"].as_array_mut().unwrap().push(json!({ "id": id(4), "name": "Second", "type": "content" }));
    c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&token), two).await;
    let cover = c.get(&format!("/api/v1/tenants/{t}/courses/{}/cover", id(1)), &token).await;
    assert_eq!(cover.status, StatusCode::OK, "{:?}", cover.body);
    let slides = cover.body["scenes"][0]["slides"].as_array().unwrap();
    assert_eq!((slides.len(), slides[0]["name"].as_str()), (1, Some("Welcome")));
    assert_eq!(cover.body["metadata"]["title"]["en"], "Safety 101");
}

#[tokio::test]
async fn tenants_cannot_see_each_other() {
    let c = Client::new().await;
    let (ada, acme) = c.signup("ada@example.com", "Acme").await;
    let (bob, _) = c.signup("bob@example.com", "Globex").await;
    c.json("POST", &format!("/api/v1/tenants/{acme}/courses"), Some(&ada), course()).await;

    for uri in [
        format!("/api/v1/tenants/{acme}/courses"),
        format!("/api/v1/tenants/{acme}/courses/{}", id(1)),
        format!("/api/v1/tenants/{acme}/courses/{}/cover", id(1)),
    ] {
        assert_eq!(c.get(&uri, &bob).await.status, StatusCode::NOT_FOUND, "{uri}");
    }
    let r = c.json("POST", &format!("/api/v1/tenants/{acme}/courses"), Some(&bob), course()).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn roles_are_enforced() {
    let c = Client::new().await;
    let (owner, t) = c.signup("ada@example.com", "Acme").await;
    let (viewer, _) = c.signup("val@example.com", "Val's Org").await;
    join(&c, &owner, &t, "val@example.com", "viewer", &viewer).await;

    c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&owner), course()).await;
    assert_eq!(c.get(&format!("/api/v1/tenants/{t}/courses"), &viewer).await.status, StatusCode::OK);
    let write = c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&viewer), course()).await;
    assert_eq!(write.status, StatusCode::FORBIDDEN);
    let escalate = c.json("POST", &format!("/api/v1/tenants/{t}/members"), Some(&viewer), json!({ "email": "val@example.com", "role": "owner" })).await;
    assert_eq!(escalate.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_admin_turns_a_contributors_access_off_and_on() {
    let c = Client::new().await;
    let (owner, t) = c.signup("ada@example.com", "Acme").await;
    let (admin, _) = c.signup("al@example.com", "Al's Org").await;
    let (bob, _) = c.signup("bob@example.com", "Bob's Org").await;
    join(&c, &owner, &t, "al@example.com", "admin", &admin).await;
    join(&c, &owner, &t, "bob@example.com", "author", &bob).await;
    c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&owner), course()).await;
    let courses = format!("/api/v1/tenants/{t}/courses");
    let members = c.get(&format!("/api/v1/tenants/{t}/members"), &admin).await.body;
    let user = |email: &str| members["members"].as_array().unwrap().iter().find(|m| m["email"] == email).unwrap()["userId"].as_str().unwrap().to_owned();
    let (bob_id, owner_id, admin_id) = (user("bob@example.com"), user("ada@example.com"), user("al@example.com"));
    let access = |by: &str, who: &str, on: bool| {
        let (by, uri) = (by.to_owned(), format!("/api/v1/tenants/{t}/members/{who}/access"));
        let c = &c;
        async move { c.json("POST", &uri, Some(&by), json!({ "on": on })).await }
    };

    assert_eq!(access(&admin, &bob_id, false).await.status, StatusCode::NO_CONTENT);
    let off = c.get(&courses, &bob).await;
    assert_eq!(off.status, StatusCode::FORBIDDEN);
    assert!(off.body["message"].as_str().unwrap().contains("turned off your access"), "{:?}", off.body);
    let me = c.get("/api/v1/me", &bob).await.body;
    let acme = me["tenants"].as_array().unwrap().iter().find(|x| x["id"] == t.as_str()).unwrap().clone();
    assert_eq!(acme["suspended"], true);
    assert_eq!(acme["role"], "author", "they keep their role");
    // They still use their own organisation.
    let own = me["tenants"].as_array().unwrap().iter().find(|x| x["id"] != t.as_str()).unwrap()["id"].as_str().unwrap().to_owned();
    assert_eq!(c.get(&format!("/api/v1/tenants/{own}/courses"), &bob).await.status, StatusCode::OK);
    let listed = c.get(&format!("/api/v1/tenants/{t}/members"), &owner).await.body;
    assert!(listed["members"].as_array().unwrap().iter().any(|m| m["userId"] == bob_id.as_str() && m["suspended"] == true));

    assert_eq!(access(&admin, &bob_id, true).await.status, StatusCode::NO_CONTENT);
    assert_eq!(c.get(&courses, &bob).await.status, StatusCode::OK);

    // Not someone above you, not yourself, and not without ManageMembers.
    assert_eq!(access(&admin, &owner_id, false).await.status, StatusCode::FORBIDDEN);
    assert_eq!(access(&admin, &admin_id, false).await.status, StatusCode::FORBIDDEN);
    assert_eq!(access(&bob, &admin_id, false).await.status, StatusCode::FORBIDDEN);
    // An admin whose own access is off can't manage anyone.
    assert_eq!(access(&owner, &admin_id, false).await.status, StatusCode::NO_CONTENT);
    assert_eq!(access(&admin, &bob_id, false).await.status, StatusCode::FORBIDDEN);
    assert_eq!(access(&owner, &id(9), false).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn cookie_writes_need_the_csrf_header() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let uri = format!("/api/v1/tenants/{t}/courses");
    let with_cookie = |csrf: bool| {
        let mut b = Request::post(&uri).header("content-type", "application/json").header("cookie", format!("scormcraft_session={token}"));
        if csrf {
            b = b.header("x-scormcraft-csrf", "1");
        }
        b.body(Body::from(course().to_string())).unwrap()
    };
    assert_eq!(c.send(with_cookie(false)).await.status, StatusCode::FORBIDDEN);
    assert_eq!(c.send(with_cookie(true)).await.status, StatusCode::CREATED);
    let read = Request::get(&uri).header("cookie", format!("scormcraft_session={token}")).body(Body::empty()).unwrap();
    assert_eq!(c.send(read).await.status, StatusCode::OK);
}

#[tokio::test]
async fn asset_upload_and_safe_download() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#;
    let req = Request::post(format!("/api/v1/tenants/{t}/assets?name=logo.svg"))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "image/svg+xml")
        .body(Body::from(&svg[..]))
        .unwrap();
    let up = c.send(req).await;
    assert_eq!(up.status, StatusCode::CREATED, "{:?}", up.body);
    let asset = up.body["id"].as_str().unwrap();

    let file = c.get(&format!("/api/v1/tenants/{t}/assets/{asset}/content"), &token).await;
    assert_eq!(file.status, StatusCode::OK);
    assert_eq!(file.bytes, svg);
    assert_eq!(file.headers["content-type"], "image/svg+xml");
    assert!(file.headers["content-security-policy"].to_str().unwrap().starts_with("sandbox"));
    assert_eq!(file.headers["x-content-type-options"], "nosniff");
    let path = up.body["path"].as_str().unwrap();
    let by_path = c.get(&format!("/api/v1/tenants/{t}/{path}"), &token).await;
    assert_eq!(by_path.bytes, svg);
    assert!(by_path.headers["content-security-policy"].to_str().unwrap().starts_with("sandbox"));

    let exe = Request::post(format!("/api/v1/tenants/{t}/assets?name=x.exe"))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/x-msdownload")
        .body(Body::from("MZ"))
        .unwrap();
    assert_eq!(c.send(exe).await.status, StatusCode::UNPROCESSABLE_ENTITY);

    // A type is only a claim: a page, notes or a program sent as media is refused.
    for (ct, body) in [("image/png", &b"<html><script>x</script>"[..]), ("font/woff2", b"just some notes, not a font"), ("application/pdf", b"MZ\x90\0")] {
        let r = c.send(authed("POST", &format!("/api/v1/tenants/{t}/assets?name=x"), &token, Some(ct), body)).await;
        assert_eq!((r.status, r.body["issues"][0]["path"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("/file")), "{ct}: {:?}", r.body);
    }
    assert!(c.get(&format!("/api/v1/tenants/{t}/assets"), &token).await.body["items"].as_array().unwrap().len() == 1, "only the SVG was kept");
}

#[tokio::test]
async fn media_answers_byte_ranges_so_players_can_seek() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let audio: Vec<u8> = b"ID3".iter().copied().chain((0..=255u8).cycle()).take(1000).collect();
    let req = Request::post(format!("/api/v1/tenants/{t}/assets?name=voice.mp3"))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "audio/mpeg")
        .body(Body::from(audio.clone()))
        .unwrap();
    let up = c.send(req).await;
    assert_eq!(up.status, StatusCode::CREATED, "{:?}", up.body);
    let uri = format!("/api/v1/tenants/{t}/{}", up.body["path"].as_str().unwrap());
    let ranged = |range: &'static str| {
        let req = Request::get(&uri).header("authorization", format!("Bearer {token}")).header("range", range);
        c.send(req.body(Body::empty()).unwrap())
    };

    let whole = c.get(&uri, &token).await;
    assert_eq!((whole.status, whole.bytes.len()), (StatusCode::OK, 1000));
    assert_eq!(whole.headers["accept-ranges"], "bytes");

    let r = ranged("bytes=100-199").await;
    assert_eq!(r.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(r.bytes, &audio[100..200]);
    assert_eq!(r.headers["content-range"], "bytes 100-199/1000");
    assert_eq!(r.headers["content-length"], "100");
    let r = ranged("bytes=990-").await;
    assert_eq!((r.status, &r.bytes[..]), (StatusCode::PARTIAL_CONTENT, &audio[990..]));
    let r = ranged("bytes=-5").await;
    assert_eq!((r.status, &r.bytes[..]), (StatusCode::PARTIAL_CONTENT, &audio[995..]));
    assert_eq!(r.headers["content-range"], "bytes 995-999/1000");
    // An end past the file is cut to it; a start past it can't be served.
    let r = ranged("bytes=900-5000").await;
    assert_eq!((r.status, &r.bytes[..]), (StatusCode::PARTIAL_CONTENT, &audio[900..]));
    let r = ranged("bytes=1000-").await;
    assert_eq!(r.status, StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(r.headers["content-range"], "bytes */1000");
    // Several ranges at once get the whole file.
    let r = ranged("bytes=0-1, 5-6").await;
    assert_eq!((r.status, r.bytes.len()), (StatusCode::OK, 1000));
}

#[tokio::test]
async fn validate_reports_issues_without_saving() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let ok = c.json("POST", "/api/v1/validate", Some(&token), course()).await;
    assert_eq!(ok.body["valid"], true);

    let mut bad = course();
    bad["metadata"]["language"] = json!("fr");
    let r = c.json("POST", "/api/v1/validate", Some(&token), bad).await;
    assert_eq!(r.body["valid"], false);
    assert_eq!(r.body["issues"][0]["path"], "/metadata/supportedLocales");

    let garbage = c.json("POST", "/api/v1/validate", Some(&token), json!({ "id": "nope" })).await;
    assert_eq!(garbage.body["valid"], false);
    assert!(c.get(&format!("/api/v1/tenants/{t}/courses"), &token).await.body["items"].as_array().unwrap().is_empty());
}

/// POST a course file to the import endpoint.
async fn import(c: &Client, token: &str, t: &str, body: impl Into<Body>) -> Res {
    c.send(authed("POST", &format!("/api/v1/tenants/{t}/import"), token, None, body)).await
}

#[tokio::test]
async fn imports_a_scormcraft_course_file_as_a_new_course_each_time() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let file = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/courses/phishing-awareness.json")).unwrap();
    let first = import(&c, &token, &t, file.clone()).await;
    assert_eq!(first.status, StatusCode::CREATED, "{:?}", first.body);
    assert_eq!(first.body["format"], "scormcraft");
    let second = import(&c, &token, &t, file).await;
    assert_eq!(second.status, StatusCode::CREATED, "{:?}", second.body);
    assert_ne!(first.body["course"]["id"], second.body["course"]["id"]);
    let list = c.get(&format!("/api/v1/tenants/{t}/courses"), &token).await;
    assert_eq!(list.body["items"].as_array().unwrap().len(), 2);
}

/// A one-page SCORM 1.2 package with a picture.
fn scorm_zip() -> Vec<u8> {
    use std::io::Write;
    let manifest = r#"<?xml version="1.0"?>
<manifest identifier="m" version="1.2" xmlns="http://www.imsproject.org/xsd/imscp_rootv1p1p2"
          xmlns:adlcp="http://www.adlnet.org/xsd/adlcp_rootv1p2">
  <metadata><schema>ADL SCORM</schema><schemaversion>1.2</schemaversion></metadata>
  <organizations default="o"><organization identifier="o"><title>Safety 101</title>
    <item identifier="i1" identifierref="r1"><title>Welcome</title></item>
  </organization></organizations>
  <resources><resource identifier="r1" type="webcontent" adlcp:scormtype="sco" href="index.html">
    <file href="index.html"/><file href="hard-hat.png"/></resource></resources>
</manifest>"#;
    let page = "<html><body><h1>Welcome</h1><p>Wear your hard hat on site.</p><img src=\"hard-hat.png\" alt=\"A hard hat\"></body></html>";
    // The smallest valid PNG: one transparent pixel.
    let png: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
        0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00,
        0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    let opts = zip::write::SimpleFileOptions::default();
    for (name, bytes) in [("imsmanifest.xml", manifest.as_bytes()), ("index.html", page.as_bytes()), ("hard-hat.png", png)] {
        zip.start_file(name, opts).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    out.into_inner()
}

#[tokio::test]
async fn imports_a_scorm_package_and_keeps_its_files() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let r = import(&c, &token, &t, scorm_zip()).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert!(r.body["format"].as_str().unwrap().starts_with("scorm"), "{:?}", r.body["format"]);
    assert_eq!(r.body["pendingAssets"], 0, "{:?}", r.body["notes"]);
    let id = r.body["course"]["id"].as_str().unwrap();
    let course = c.get(&format!("/api/v1/tenants/{t}/courses/{id}"), &token).await;
    let text = course.body.to_string();
    assert!(text.contains("hard hat"), "the page's text was converted");
    assert!(!text.contains("scorm-import/"), "every placeholder was swapped for an uploaded asset");
    let assets = c.get(&format!("/api/v1/tenants/{t}/assets"), &token).await;
    assert_eq!(assets.body["items"].as_array().unwrap().len(), 1);
}

/// A small Storyline file: one scene of two slides, with a picture, AI
/// narration with captions, a button that jumps to the second slide, and a
/// file the story names that the zip does not hold.
fn story_zip() -> Vec<u8> {
    story_zip_with(b"\x89PNG\r\n\x1a\n")
}

/// The same file with `pic` (8 bytes) as the picture's file.
fn story_zip_with(pic: &[u8; 8]) -> Vec<u8> {
    use std::io::Write;
    let story = r#"<story>
  <varLst><var g="v1" name="Score" dataType="num" val="0" type="user"/></varLst>
  <mediaLst><mediaLst>
    <media g="m-pic" type="Png" displayName="hat.png" bytes="8"/>
    <audio g="m-aud" type="Mp3" displayName="Welcome" bytes="9"><aiAudioTts text="Welcome aboard." voiceId="voice123"/></audio>
    <media g="m-vtt" type="Vtt" displayName="" bytes="46"/>
    <media g="m-gone" type="Png" displayName="gone.png" bytes="12345"/>
  </mediaLst></mediaLst>
  <sceneLst><scene name="Safety"><sldIdLst><sldId>R1</sldId><sldId>R2</sldId></sldIdLst></scene></sceneLst>
  <propLst><prop id="15"><sz w="960" h="540"/></prop></propLst>
  <defaultVoice langCode="en-US"/>
</story>"#;
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Type="slide" Target="/story/slides/slide.xml" Id="R1"/>
  <Relationship Type="slide" Target="/story/slides/slide2.xml" Id="R2"/></Relationships>"#;
    let doc = "&lt;Document&gt;&lt;Content&gt;&lt;Block&gt;&lt;Span Text=\"Wear your hard hat.\"/&gt;&lt;/Block&gt;&lt;/Content&gt;&lt;/Document&gt;";
    let slide1 = format!(
        r#"<sld g="s1" name="Welcome"><tmProps min="4000"/><shapeLst>
  <textBox g="t1" name="Text Box"><trigLst/><loc l="40" t="40" r="500" b="100"/><text>{doc}</text><plain>Wear your hard hat.</plain></textBox>
  <pic g="p1" name="Hat" assetG="m-pic"><trigLst/><loc l="40" t="120" r="200" b="260"/></pic>
  <pic g="p2" name="Gone" assetG="m-gone"><trigLst/><loc l="0" t="0" r="10" b="10"/></pic>
  <aisound g="a1" assetG="m-aud"><tmCtxLst><sndTmCtx start="0" dur="3000"/></tmCtxLst><loc l="-38" t="511" r="-8" b="540"/><sndProps ccG="m-vtt"/></aisound>
  <btn g="b1" name="Next"><trigLst><trig><data event="OnClick" action="jumpToSlide" actSubType="spec"><slide jumpG="s2"/></data><condLst/></trig></trigLst>
    <loc l="400" t="440" r="560" b="490"/><plain>Next</plain></btn>
</shapeLst></sld>"#
    );
    let slide2 = r#"<sld g="s2" name="Done"><shapeLst/></sld>"#;
    let vtt = "WEBVTT\n\n00:00:00.000 --> 00:00:02.000\nWelcome aboard.\n";
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    let opts = zip::write::SimpleFileOptions::default();
    let files: [(&str, &[u8]); 7] = [
        ("story/story.xml", story.as_bytes()),
        ("story/_rels/story.xml.rels", rels.as_bytes()),
        ("story/slides/slide.xml", slide1.as_bytes()),
        ("story/slides/slide2.xml", slide2.as_bytes()),
        ("story/media/RhatPicture.png", pic),
        ("story/media/RwelcomeAudio.mp3", b"ID3-audio"),
        ("story/media/RwelcomeCaps.vtt", vtt.as_bytes()),
    ];
    for (name, bytes) in files {
        zip.start_file(name, opts).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    out.into_inner()
}

#[tokio::test]
async fn imports_a_storyline_file_and_keeps_its_media() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let r = import(&c, &token, &t, story_zip()).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(r.body["format"], "storyline");
    assert_eq!(r.body["pendingAssets"], 0, "{:?}", r.body["notes"]);
    let notes = r.body["notes"].to_string();
    assert!(notes.contains("not in the Storyline file"), "the missing picture is noted: {notes}");
    let id = r.body["course"]["id"].as_str().unwrap();
    let course = c.get(&format!("/api/v1/tenants/{t}/courses/{id}"), &token).await;
    let text = course.body.to_string();
    assert!(text.contains("Wear your hard hat."), "the slide's text was converted");
    assert!(text.contains("Welcome aboard."), "the captions were converted");
    assert!(text.contains("voice123"), "the narration's voice was kept");
    assert!(!text.contains("story-import/"), "every placeholder was swapped for an uploaded asset");
    let scene = &course.body["course"]["scenes"][0];
    assert_eq!(scene["name"], "Safety");
    assert_eq!(scene["slides"][0]["triggers"][0]["actions"][0]["type"], "goToSlide");
    let list = c.get(&format!("/api/v1/tenants/{t}/courses"), &token).await;
    assert_eq!(list.body["items"][0]["slideCount"], 2);
    let assets = c.get(&format!("/api/v1/tenants/{t}/assets"), &token).await;
    let kinds: Vec<&str> = assets.body["items"].as_array().unwrap().iter().filter_map(|a| a["type"].as_str()).collect();
    assert_eq!(kinds.iter().filter(|k| **k != "font").count(), 2, "the picture and the narration are stored; captions travel in the course: {kinds:?}");
    assert!(kinds.contains(&"font"), "and the font the text names, from SCORMCraft's own: {kinds:?}");
}

#[tokio::test]
async fn an_imported_file_whose_bytes_are_not_its_type_is_not_kept() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    // A picture named .png that is really a web page.
    let r = import(&c, &token, &t, story_zip_with(b"<html>!!")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(r.body["pendingAssets"], 1, "{:?}", r.body["notes"]);
    assert!(
        r.body["notes"]
            .to_string()
            .contains("is not a image/png file"),
        "{:?}",
        r.body["notes"]
    );
    let assets = c.get(&format!("/api/v1/tenants/{t}/assets"), &token).await;
    assert!(
        !assets.body["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["type"] == "image"),
        "{:?}",
        assets.body
    );
}

/// A two-slide PowerPoint deck: a title, a picture, speaker notes and a fade.
fn pptx_zip() -> Vec<u8> {
    use std::io::Write;
    let ns = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let rels = |body: &str| format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{body}</Relationships>"#);
    let tree = |shapes: &str| format!(r#"<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree></p:cSld>"#);
    let text = r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="Title"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="914400" y="914400"/><a:ext cx="5486400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr sz="4000" b="1"/><a:t>Wear your hard hat</a:t></a:r></a:p></p:txBody></p:sp>"#;
    let pic = r#"<p:pic><p:nvPicPr><p:cNvPr id="3" name="Hat" descr="A hard hat"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId5"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="914400" y="2743200"/><a:ext cx="1828800" cy="1828800"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#;
    let notes = format!(r#"<p:notes {ns}><p:cSld><p:spTree><p:sp><p:nvSpPr><p:cNvPr id="2" name="Notes"/><p:cNvSpPr/><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Say hello, then show the hat.</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:notes>"#);
    // The smallest valid PNG: one transparent pixel.
    let png: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
        0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00,
        0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let files: Vec<(&str, Vec<u8>)> = vec![
        ("[Content_Types].xml", b"<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"/>".to_vec()),
        ("_rels/.rels", rels(&format!(r#"<Relationship Id="rId1" Type="{rel}/officeDocument" Target="ppt/presentation.xml"/>"#)).into_bytes()),
        ("docProps/core.xml", br#"<cp:coreProperties xmlns:cp="c" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Site safety</dc:title><dc:creator>Ada</dc:creator></cp:coreProperties>"#.to_vec()),
        (
            "ppt/presentation.xml",
            format!(r#"<p:presentation {ns}><p:sldIdLst><p:sldId id="256" r:id="rId2"/><p:sldId id="257" r:id="rId3"/></p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/></p:presentation>"#).into_bytes(),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&format!(r#"<Relationship Id="rId2" Type="{rel}/slide" Target="slides/slide1.xml"/><Relationship Id="rId3" Type="{rel}/slide" Target="slides/slide2.xml"/>"#)).into_bytes(),
        ),
        ("ppt/slides/slide1.xml", format!(r#"<p:sld {ns}>{}<p:transition spd="med"><p:fade/></p:transition></p:sld>"#, tree(&format!("{text}{pic}"))).into_bytes()),
        (
            "ppt/slides/_rels/slide1.xml.rels",
            rels(&format!(r#"<Relationship Id="rId5" Type="{rel}/image" Target="../media/hat.png"/><Relationship Id="rId6" Type="{rel}/notesSlide" Target="../notesSlides/notesSlide1.xml"/>"#)).into_bytes(),
        ),
        ("ppt/notesSlides/notesSlide1.xml", notes.into_bytes()),
        ("ppt/slides/slide2.xml", format!(r#"<p:sld {ns}>{}</p:sld>"#, tree("")).into_bytes()),
        ("ppt/media/hat.png", png.to_vec()),
    ];
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    let opts = zip::write::SimpleFileOptions::default();
    for (name, bytes) in &files {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    out.into_inner()
}

#[tokio::test]
async fn imports_a_powerpoint_deck_and_keeps_its_pictures() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let r = import(&c, &token, &t, pptx_zip()).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(r.body["format"], "pptx");
    assert_eq!(r.body["pendingAssets"], 0, "{:?}", r.body["notes"]);
    let id = r.body["course"]["id"].as_str().unwrap();
    let course = c.get(&format!("/api/v1/tenants/{t}/courses/{id}"), &token).await;
    let text = course.body.to_string();
    assert!(text.contains("Wear your hard hat"), "the slide's text was converted");
    assert!(text.contains("Say hello, then show the hat."), "the speaker notes were kept");
    assert!(!text.contains("scorm-import/"), "every placeholder was swapped for an uploaded asset");
    let slides = course.body["course"]["scenes"][0]["slides"].as_array().cloned().unwrap_or_else(|| course.body["scenes"][0]["slides"].as_array().cloned().unwrap());
    assert_eq!(slides.len(), 2);
    assert_eq!(slides[0]["name"], "Wear your hard hat");
    assert_eq!(slides[0]["transition"]["type"], "fade");
    let assets = c.get(&format!("/api/v1/tenants/{t}/assets"), &token).await;
    // The picture, plus the files of any shipped font the slides are set in.
    let pictures = assets.body["items"].as_array().unwrap().iter().filter(|a| !a.to_string().contains("font/woff2")).count();
    assert_eq!(pictures, 1);
    // A SCORM package is still told apart from a deck.
    let scorm = import(&c, &token, &t, scorm_zip()).await;
    assert!(scorm.body["format"].as_str().unwrap().starts_with("scorm"));
}

#[tokio::test]
async fn a_storyline_file_that_is_not_a_course_is_refused_with_a_reason() {
    use std::io::Write;
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    zip.start_file("story/story.xml", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(b"<story><sceneLst/></story>").unwrap();
    zip.finish().unwrap();
    let r = import(&c, &token, &t, out.into_inner()).await;
    assert!(r.status.is_client_error(), "{:?}", r.body);
    assert!(r.body.to_string().contains("no slides"), "{:?}", r.body);
}

#[tokio::test]
async fn import_refuses_what_it_cannot_read() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let junk = import(&c, &token, &t, "definitely not a course").await;
    assert_eq!(junk.status, StatusCode::BAD_REQUEST);
    let not_scorm = import(&c, &token, &t, b"PK\x03\x04 broken zip".to_vec()).await;
    assert_eq!(not_scorm.status, StatusCode::BAD_REQUEST, "{:?}", not_scorm.body);
}

#[tokio::test]
async fn serves_the_studio_with_spa_fallback_but_not_for_api_paths() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("index.html"), "<!doctype html><p>studio</p>").unwrap();
    std::fs::write(dir.path().join("app.js"), "console.log(1)").unwrap();
    let db = Database::in_memory().await.unwrap();
    let media = tempfile::tempdir().unwrap();
    let config = Config { studio_dir: Some(dir.path().into()), ..Config::default() };
    let c = Client { app: app(AppState::new(db, Arc::new(LocalBlobStore::new(media.path())), config)), _media: media };

    let page = c.send(Request::get("/courses/123/edit").body(Body::empty()).unwrap()).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&page.bytes).contains("studio"));
    let js = c.send(Request::get("/app.js").body(Body::empty()).unwrap()).await;
    assert_eq!(String::from_utf8_lossy(&js.bytes), "console.log(1)");
    // Build files keep their names, so the browser must check them each time.
    for res in [&page, &js] {
        assert_eq!(res.headers["cache-control"], "no-cache");
    }
    let api = c.send(Request::get("/api/nope").body(Body::empty()).unwrap()).await;
    assert_eq!(api.status, StatusCode::NOT_FOUND);
    assert_eq!(api.body["error"], "not_found");
}

/// The start of a PNG: enough for an upload to be taken as a picture.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

/// `n` bytes of "PNG": its signature, then `fill`.
fn png_of(n: usize, fill: u8) -> Vec<u8> {
    let mut v = vec![fill; n];
    let k = n.min(8);
    v[..k].copy_from_slice(&PNG[..k]);
    v
}

fn authed(method: &str, uri: &str, token: &str, content_type: Option<&str>, body: impl Into<Body>) -> Request<Body> {
    let mut b = Request::builder().method(method).uri(uri).header("authorization", format!("Bearer {token}"));
    if let Some(ct) = content_type {
        b = b.header("content-type", ct);
    }
    b.body(body.into()).unwrap()
}

#[tokio::test]
async fn every_error_is_an_error_body_with_a_code() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let base = format!("/api/v1/tenants/{t}");
    let expect = |r: &Res, status: StatusCode, code: &str| {
        assert_eq!(r.status, status, "{:?}", r.body);
        assert_eq!(r.body["error"], code, "{:?}", r.body);
        assert!(r.body["message"].as_str().is_some_and(|m| !m.is_empty()));
        assert!(r.headers.contains_key("x-request-id"));
    };

    // Path and query parameters that don't parse.
    expect(&c.get(&format!("{base}/courses/not-an-id"), &token).await, StatusCode::BAD_REQUEST, "malformed");
    expect(&c.get(&format!("{base}/courses/{}/revisions/abc", id(1)), &token).await, StatusCode::BAD_REQUEST, "malformed");
    expect(&c.get("/api/v1/tenants/nope/courses", &token).await, StatusCode::BAD_REQUEST, "malformed");
    expect(&c.get(&format!("{base}/courses?limit=lots"), &token).await, StatusCode::BAD_REQUEST, "malformed");
    // Parameters that parse but break a rule carry an issue path.
    let r = c.get(&format!("{base}/courses?limit=0"), &token).await;
    expect(&r, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    assert_eq!(r.body["issues"][0]["path"], "/limit");
    let r = c.get(&format!("{base}/assets?cursor=zz"), &token).await;
    assert_eq!(r.body["issues"][0]["path"], "/cursor");
    // Upload without ?name=.
    let r = c.send(authed("POST", &format!("{base}/assets"), &token, Some("image/png"), "x")).await;
    expect(&r, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    assert_eq!(r.body["issues"][0]["path"], "/name");

    // Bodies: syntax, shape, content type, size, method, route.
    expect(&c.send(authed("POST", &format!("{base}/courses"), &token, Some("application/json"), "{nope")).await, StatusCode::BAD_REQUEST, "malformed");
    let r = c.json("POST", &format!("{base}/courses"), Some(&token), json!({ "id": "x" })).await;
    expect(&r, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    assert_eq!(r.body["issues"][0]["path"], "");
    expect(&c.send(authed("POST", &format!("{base}/courses"), &token, Some("text/plain"), "{}")).await, StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_media_type");
    expect(&c.send(authed("PATCH", &format!("{base}/courses"), &token, None, Body::empty())).await, StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed");
    expect(&c.get("/api/v1/nope", &token).await, StatusCode::NOT_FOUND, "not_found");
    expect(&c.get("/api/me", &token).await, StatusCode::NOT_FOUND, "not_found");

    // Auth.
    let r = c.send(Request::get("/api/v1/me").body(Body::empty()).unwrap()).await;
    expect(&r, StatusCode::UNAUTHORIZED, "unauthorized");
    assert!(r.headers["www-authenticate"].to_str().unwrap().starts_with("Bearer"));
    let r = c.json("POST", "/api/v1/auth/login", None, json!({ "email": "ada@example.com", "password": "wrong wrong wrong" })).await;
    expect(&r, StatusCode::UNAUTHORIZED, "invalid_credentials");
    let cookie = Request::post(format!("{base}/courses")).header("cookie", format!("scormcraft_session={token}")).body(Body::empty()).unwrap();
    expect(&c.send(cookie).await, StatusCode::FORBIDDEN, "csrf_required");
}

#[tokio::test]
async fn oversized_bodies_are_payload_too_large_errors() {
    let db = Database::in_memory().await.unwrap();
    let media = tempfile::tempdir().unwrap();
    let config = Config { max_json_bytes: 300, ..Config::default() };
    let c = Client { app: app(AppState::new(db, Arc::new(LocalBlobStore::new(media.path())), config)), _media: media };
    let (token, _) = c.signup("ada@example.com", "Acme").await;
    let big = json!({ "email": "a@example.com", "password": "x".repeat(400), "name": "A", "organization": "O" });
    let r = c.json("POST", "/api/v1/auth/signup", None, big).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE, "{:?}", r.body);
    assert_eq!(r.body["error"], "payload_too_large");
    // Handlers that take raw bytes get the same shape from the safety net.
    let r = c.send(authed("POST", "/api/v1/validate", &token, None, "x".repeat(400))).await;
    assert_eq!((r.status, r.body["error"].as_str()), (StatusCode::PAYLOAD_TOO_LARGE, Some("payload_too_large")));
}

#[tokio::test]
async fn lists_are_paged_newest_first_and_creates_say_where() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let base = format!("/api/v1/tenants/{t}/courses");
    for n in 1..=5u32 {
        let mut course = course();
        course["id"] = json!(id(n));
        let r = c.json("POST", &base, Some(&token), course).await;
        assert_eq!(r.status, StatusCode::CREATED);
        assert_eq!(r.headers["location"], format!("{base}/{}", id(n)).as_str());
    }
    let mut seen = vec![];
    let mut uri = format!("{base}?limit=2");
    let mut pages = 0;
    loop {
        let page = c.get(&uri, &token).await;
        assert_eq!(page.status, StatusCode::OK);
        seen.extend(page.body["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_owned()));
        pages += 1;
        match page.body["nextCursor"].as_str() {
            Some(cursor) => uri = format!("{base}?limit=2&cursor={cursor}"),
            None => break,
        }
    }
    assert_eq!(pages, 3);
    // Newest first, each course once.
    assert_eq!(seen, (1..=5u32).rev().map(id).collect::<Vec<_>>());

    // Revisions page the same way.
    for rev in 1..=3u64 {
        let r = c.json("PUT", &format!("{base}/{}", id(1)), Some(&token), json!({ "revision": rev, "course": { "id": id(1), "metadata": { "title": { "en": format!("v{rev}") } }, "scenes": course()["scenes"] } })).await;
        assert_eq!(r.status, StatusCode::OK, "{:?}", r.body);
    }
    let first = c.get(&format!("{base}/{}/revisions?limit=3", id(1)), &token).await;
    let revs: Vec<_> = first.body["items"].as_array().unwrap().iter().map(|r| r["revision"].as_u64().unwrap()).collect();
    assert_eq!(revs, [4, 3, 2]);
    let cursor = first.body["nextCursor"].as_str().unwrap();
    let rest = c.get(&format!("{base}/{}/revisions?limit=3&cursor={cursor}", id(1)), &token).await;
    assert_eq!(rest.body["items"].as_array().unwrap().len(), 1);
    assert!(rest.body["nextCursor"].is_null());
}

#[tokio::test]
async fn uploads_say_where_the_asset_is() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let up = c.send(authed("POST", &format!("/api/v1/tenants/{t}/assets?name=a.png"), &token, Some("image/png"), PNG)).await;
    assert_eq!(up.status, StatusCode::CREATED, "{:?}", up.body);
    let loc = up.headers["location"].to_str().unwrap().to_owned();
    assert_eq!(c.get(&loc, &token).await.body["id"], up.body["id"]);
    let list = c.get(&format!("/api/v1/tenants/{t}/assets"), &token).await;
    assert_eq!(list.body["items"][0]["id"], up.body["id"]);
}

fn login_from(ip: &str, email: &str, password: &str) -> Request<Body> {
    let mut req = Request::post("/api/v1/auth/login")
        .header("content-type", "application/json")
        .body(Body::from(json!({ "email": email, "password": password }).to_string()))
        .unwrap();
    let addr: std::net::SocketAddr = format!("{ip}:40000").parse().unwrap();
    req.extensions_mut().insert(axum::extract::ConnectInfo(addr));
    req
}

fn expect_rate_limited(r: &Res) {
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{:?}", r.body);
    assert_eq!(r.body["error"], "rate_limited");
    let secs: u64 = r.headers["retry-after"].to_str().unwrap().parse().unwrap();
    assert!(secs >= 1);
}

fn generous() -> scormcraft_server::Limits {
    let lots = Rate::new(1000, Duration::from_secs(60));
    scormcraft_server::Limits {
        login_per_ip: lots,
        login_per_account: lots,
        signup_per_ip: lots,
        signup_per_email: lots,
        validate_per_user: lots,
        import_per_user: lots,
        ..Default::default()
    }
}

#[tokio::test]
async fn logins_are_rate_limited_per_address() {
    let limits = scormcraft_server::Limits { login_per_ip: Rate::new(3, Duration::from_secs(60)), ..generous() };
    let c = Client::with(Config { limits, ..Config::default() }).await;
    c.signup("ada@example.com", "Acme").await;
    for _ in 0..3 {
        assert_eq!(c.send(login_from("10.0.0.1", "ada@example.com", "wrong wrong wrong")).await.status, StatusCode::UNAUTHORIZED);
    }
    // The fourth is refused before any password work, right or wrong.
    expect_rate_limited(&c.send(login_from("10.0.0.1", "ada@example.com", "correct horse battery")).await);
    // Another address has its own allowance.
    assert_eq!(c.send(login_from("10.0.0.2", "ada@example.com", "correct horse battery")).await.status, StatusCode::OK);
}

#[tokio::test]
async fn failed_logins_are_rate_limited_per_account() {
    let limits = scormcraft_server::Limits { login_per_account: Rate::new(2, Duration::from_secs(600)), ..generous() };
    let c = Client::with(Config { limits, ..Config::default() }).await;
    c.signup("ada@example.com", "Acme").await;
    c.signup("bob@example.com", "Globex").await;
    // Successes don't use up the allowance.
    for _ in 0..3 {
        assert_eq!(c.send(login_from("10.0.0.9", "ada@example.com", "correct horse battery")).await.status, StatusCode::OK);
    }
    // Two failures from different addresses, then the account is throttled
    // whatever the address and whatever the case of the email.
    assert_eq!(c.send(login_from("10.0.0.1", "ada@example.com", "wrong wrong wrong")).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(c.send(login_from("10.0.0.2", "ada@example.com", "wrong wrong wrong")).await.status, StatusCode::UNAUTHORIZED);
    expect_rate_limited(&c.send(login_from("10.0.0.3", "ADA@example.com", "correct horse battery")).await);
    // Other accounts are unaffected.
    assert_eq!(c.send(login_from("10.0.0.3", "bob@example.com", "correct horse battery")).await.status, StatusCode::OK);
    // Unknown emails are throttled the same way, so the limit says nothing
    // about whether an account exists.
    for _ in 0..2 {
        assert_eq!(c.send(login_from("10.0.0.4", "who@example.com", "wrong wrong wrong")).await.status, StatusCode::UNAUTHORIZED);
    }
    expect_rate_limited(&c.send(login_from("10.0.0.4", "who@example.com", "wrong wrong wrong")).await);
}

#[tokio::test]
async fn signups_are_rate_limited() {
    let limits = scormcraft_server::Limits { signup_per_ip: Rate::new(2, Duration::from_secs(3600)), ..generous() };
    let c = Client::with(Config { limits, ..Config::default() }).await;
    c.signup("a@example.com", "A").await;
    c.signup("b@example.com", "B").await;
    let body = json!({ "email": "c@example.com", "password": "correct horse battery", "name": "C", "organization": "C" });
    expect_rate_limited(&c.json("POST", "/api/v1/auth/signup", None, body).await);

    let limits = scormcraft_server::Limits { signup_per_email: Rate::new(1, Duration::from_secs(3600)), ..generous() };
    let c = Client::with(Config { limits, ..Config::default() }).await;
    c.signup("a@example.com", "A").await;
    // Probing whether an email is registered is throttled per email.
    let body = json!({ "email": "A@example.com", "password": "correct horse battery", "name": "A", "organization": "A" });
    expect_rate_limited(&c.json("POST", "/api/v1/auth/signup", None, body).await);
}

#[tokio::test]
async fn password_hashing_is_bounded() {
    // No hashing slots and a short wait: a login can't queue forever.
    let limits = scormcraft_server::Limits { concurrent_hashes: 0, hash_wait: Duration::from_millis(20), ..generous() };
    let c = Client::with(Config { limits, ..Config::default() }).await;
    let r = c.json("POST", "/api/v1/auth/login", None, json!({ "email": "a@example.com", "password": "whatever123" })).await;
    expect_rate_limited(&r);
    let body = json!({ "email": "a@example.com", "password": "correct horse battery", "name": "A", "organization": "A" });
    expect_rate_limited(&c.json("POST", "/api/v1/auth/signup", None, body).await);
}

#[tokio::test]
async fn validate_is_rate_limited_per_user() {
    let limits = scormcraft_server::Limits { validate_per_user: Rate::new(2, Duration::from_secs(60)), ..generous() };
    let c = Client::with(Config { limits, ..Config::default() }).await;
    let (ada, _) = c.signup("ada@example.com", "Acme").await;
    let (bob, _) = c.signup("bob@example.com", "Globex").await;
    for _ in 0..2 {
        assert_eq!(c.json("POST", "/api/v1/validate", Some(&ada), course()).await.status, StatusCode::OK);
    }
    expect_rate_limited(&c.json("POST", "/api/v1/validate", Some(&ada), course()).await);
    assert_eq!(c.json("POST", "/api/v1/validate", Some(&bob), course()).await.status, StatusCode::OK);
}

#[tokio::test]
async fn imports_are_rate_limited_per_user() {
    let limits = scormcraft_server::Limits { import_per_user: Rate::new(2, Duration::from_secs(60)), ..generous() };
    let c = Client::with(Config { limits, ..Config::default() }).await;
    let (ada, t) = c.signup("ada@example.com", "Acme").await;
    let file = || std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/courses/phishing-awareness.json")).unwrap();
    for _ in 0..2 {
        assert_eq!(import(&c, &ada, &t, file()).await.status, StatusCode::CREATED);
    }
    expect_rate_limited(&import(&c, &ada, &t, file()).await);
}

#[tokio::test]
async fn forwarded_addresses_count_only_behind_a_trusted_proxy() {
    let limits = scormcraft_server::Limits { login_per_ip: Rate::new(1, Duration::from_secs(60)), ..generous() };
    let from = |xff: &str| {
        let mut r = login_from("10.0.0.1", "a@example.com", "wrong wrong wrong");
        r.headers_mut().insert("x-forwarded-for", xff.parse().unwrap());
        r
    };
    // Untrusted: the header is ignored, so changing it doesn't help.
    let c = Client::with(Config { limits: limits.clone(), ..Config::default() }).await;
    assert_eq!(c.send(from("1.1.1.1")).await.status, StatusCode::UNAUTHORIZED);
    expect_rate_limited(&c.send(from("2.2.2.2")).await);
    // Trusted: the last hop the proxy recorded is the client.
    let c = Client::with(Config { limits, trust_proxy: true, ..Config::default() }).await;
    assert_eq!(c.send(from("9.9.9.9, 1.1.1.1")).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(c.send(from("9.9.9.9, 2.2.2.2")).await.status, StatusCode::UNAUTHORIZED);
    expect_rate_limited(&c.send(from("2.2.2.2")).await);
}

#[tokio::test]
async fn adding_a_member_does_not_reveal_who_has_an_account() {
    let c = Client::new().await;
    let (owner, t) = c.signup("ada@example.com", "Acme").await;
    c.signup("val@example.com", "Val's Org").await;
    let members = format!("/api/v1/tenants/{t}/members");
    let known = c.json("POST", &members, Some(&owner), json!({ "email": "val@example.com", "role": "author" })).await;
    let unknown = c.json("POST", &members, Some(&owner), json!({ "email": "new@example.com", "role": "author" })).await;
    // Both are invited, alike: only the token in the link differs.
    assert_eq!(known.status, StatusCode::CREATED);
    assert_eq!(unknown.status, known.status);
    let shape = |r: &Res| (r.body["emailed"].clone(), r.body.as_object().unwrap().keys().cloned().collect::<Vec<_>>());
    assert_eq!(shape(&unknown), shape(&known));
    // Signing up with an invited address is not joining (SCORMCraft doesn't
    // verify addresses): the link is.
    let (newbie, _) = c.signup("New@Example.com", "Newbie Org").await;
    let roles = |me: Res| me.body["tenants"].as_array().unwrap().iter().map(|t| (t["id"].clone(), t["role"].clone())).collect::<Vec<_>>();
    assert!(!roles(c.get("/api/v1/me", &newbie).await).contains(&(json!(t), json!("author"))));
    // Someone else, with the link, can't use it.
    let (eve, _) = c.signup("eve@example.com", "Eve's").await;
    let taken = c.json("POST", "/api/v1/invitations/accept", Some(&eve), json!({ "token": invite_token(&unknown) })).await;
    assert_eq!(taken.status, StatusCode::UNPROCESSABLE_ENTITY, "{:?}", taken.body);
    let accept = c.json("POST", "/api/v1/invitations/accept", Some(&newbie), json!({ "token": invite_token(&unknown) })).await;
    assert_eq!((accept.status, accept.body["role"].clone()), (StatusCode::OK, json!("author")), "{:?}", accept.body);
    assert!(roles(c.get("/api/v1/me", &newbie).await).contains(&(json!(t), json!("author"))));
    // A link works once.
    let again = c.json("POST", "/api/v1/invitations/accept", Some(&newbie), json!({ "token": invite_token(&unknown) })).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    // A malformed email is still a validation error (it says nothing about accounts).
    let bad = c.json("POST", &members, Some(&owner), json!({ "email": "nope", "role": "author" })).await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bad.body["issues"][0]["path"], "/email");
}

#[tokio::test]
async fn an_organisation_keeps_its_last_owner() {
    let c = Client::new().await;
    let (owner, t) = c.signup("ada@example.com", "Acme").await;
    let (bob, _) = c.signup("bob@example.com", "Bob's").await;
    let members = format!("/api/v1/tenants/{t}/members");
    let demote = c.json("POST", &members, Some(&owner), json!({ "email": "ada@example.com", "role": "admin" })).await;
    assert_eq!(demote.status, StatusCode::UNPROCESSABLE_ENTITY, "{:?}", demote.body);
    assert_eq!(demote.body["issues"][0]["path"], "/role");
    assert_eq!(c.get("/api/v1/me", &owner).await.body["tenants"][0]["role"], "owner");
    // With a second owner, stepping down works.
    join(&c, &owner, &t, "bob@example.com", "owner", &bob).await;
    let demote = c.json("POST", &members, Some(&owner), json!({ "email": "ada@example.com", "role": "admin" })).await;
    assert_eq!(demote.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn course_ids_do_not_leak_across_tenants() {
    let c = Client::new().await;
    let (ada, acme) = c.signup("ada@example.com", "Acme").await;
    let (bob, globex) = c.signup("bob@example.com", "Globex").await;
    let r = c.json("POST", &format!("/api/v1/tenants/{acme}/courses"), Some(&ada), course()).await;
    assert_eq!(r.status, StatusCode::CREATED);
    // Bob creating a course with the same id learns nothing about Acme's:
    // it is simply his own course.
    let r = c.json("POST", &format!("/api/v1/tenants/{globex}/courses"), Some(&bob), course()).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    let mut edited = course();
    edited["metadata"]["title"]["en"] = json!("Bob's copy");
    let r = c.json("PUT", &format!("/api/v1/tenants/{globex}/courses/{}", id(1)), Some(&bob), json!({ "revision": 1, "course": edited })).await;
    assert_eq!(r.status, StatusCode::OK);
    let mine = c.get(&format!("/api/v1/tenants/{acme}/courses/{}", id(1)), &ada).await;
    assert_eq!((mine.body["revision"].as_u64(), mine.body["course"]["metadata"]["title"]["en"].as_str()), (Some(1), Some("Safety 101")));
    // A replay within the tenant is still 409.
    let r = c.json("POST", &format!("/api/v1/tenants/{acme}/courses"), Some(&ada), course()).await;
    assert_eq!((r.status, r.body["error"].as_str()), (StatusCode::CONFLICT, Some("already_exists")));
}

fn files_under(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    entries.flatten().flat_map(|e| if e.path().is_dir() { files_under(&e.path()) } else { vec![e.path()] }).collect()
}

#[test]
fn the_default_upload_limit_is_100_mib() {
    assert_eq!(Config::default().max_upload_bytes, 100 * 1024 * 1024);
}

#[tokio::test]
async fn an_import_over_the_limit_says_what_the_limit_is() {
    let c = Client::with(Config { max_import_bytes: 2 * 1024 * 1024, ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let mut zip = b"PK\x03\x04".to_vec();
    zip.resize(3 * 1024 * 1024, 0);
    let r = c.send(authed("POST", &format!("/api/v1/tenants/{t}/import"), &token, None, zip)).await;
    assert_eq!((r.status, r.body["error"].as_str()), (StatusCode::PAYLOAD_TOO_LARGE, Some("payload_too_large")), "{:?}", r.body);
    assert_eq!(r.body["message"].as_str(), Some("the file is over 2 MB, the most SCORMCraft can import"), "{:?}", r.body);
}

#[tokio::test]
async fn uploads_stream_to_storage_and_stop_at_the_limit() {
    let c = Client::with(Config { max_upload_bytes: 1024, ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let uri = format!("/api/v1/tenants/{t}/assets?name=a.png");
    // Declared too large: refused up front.
    let r = c.send(authed("POST", &uri, &token, Some("image/png"), png_of(2000, 1))).await;
    assert_eq!((r.status, r.body["error"].as_str()), (StatusCode::PAYLOAD_TOO_LARGE, Some("payload_too_large")), "{:?}", r.body);
    // Chunked, with no length: refused once the stream passes the limit.
    let chunked = |n: usize| {
        let stream = tokio_util::io::ReaderStream::with_capacity(std::io::Cursor::new(png_of(n, 2)), 100);
        authed("POST", &uri, &token, Some("image/png"), Body::from_stream(stream))
    };
    let r = c.send(chunked(5000)).await;
    assert_eq!((r.status, r.body["error"].as_str()), (StatusCode::PAYLOAD_TOO_LARGE, Some("payload_too_large")), "{:?}", r.body);
    let r = c.send(chunked(0)).await;
    assert_eq!((r.status, r.body["issues"][0]["path"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("/body")), "{:?}", r.body);
    assert!(files_under(c._media.path()).is_empty(), "refused uploads left files: {:?}", files_under(c._media.path()));
    // Up to the limit is stored and streams back whole.
    let r = c.send(chunked(1024)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(r.body["size"], 1024);
    let file = c.get(&format!("/api/v1/tenants/{t}/assets/{}/content", r.body["id"].as_str().unwrap()), &token).await;
    assert_eq!(file.headers["content-length"], "1024");
    assert_eq!(file.bytes, png_of(1024, 2));
}

#[tokio::test]
async fn media_by_path_is_revalidated_and_content_by_id_is_immutable() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let up = c.send(authed("POST", &format!("/api/v1/tenants/{t}/assets?name=a.png"), &token, Some("image/png"), PNG)).await;
    let by_id = c.get(&format!("/api/v1/tenants/{t}/assets/{}/content", up.body["id"].as_str().unwrap()), &token).await;
    assert_eq!(by_id.headers["cache-control"], "private, max-age=31536000, immutable");

    let uri = format!("/api/v1/tenants/{t}/{}", up.body["path"].as_str().unwrap());
    let first = c.get(&uri, &token).await;
    assert_eq!(first.headers["cache-control"], "private, no-cache");
    let tag = first.headers["etag"].to_str().unwrap().to_owned();
    assert_eq!(tag, format!("\"{}\"", up.body["id"].as_str().unwrap()));
    let again = Request::get(&uri).header("authorization", format!("Bearer {token}")).header("if-none-match", &tag);
    let again = c.send(again.body(Body::empty()).unwrap()).await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);
    assert!(again.bytes.is_empty());
    let stale = Request::get(&uri).header("authorization", format!("Bearer {token}")).header("if-none-match", "\"other\"");
    assert_eq!(c.send(stale.body(Body::empty()).unwrap()).await.bytes, PNG);
}

#[tokio::test]
async fn session_cookies_are_secure_by_default() {
    let body = json!({ "email": "ada@example.com", "password": "correct horse battery", "name": "Ada", "organization": "Acme" });
    let c = Client::new().await;
    let r = c.json("POST", "/api/v1/auth/signup", None, body.clone()).await;
    let cookie = r.headers["set-cookie"].to_str().unwrap();
    assert!(cookie.contains("; Secure") && cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"), "{cookie}");
    let token = r.body["token"].as_str().unwrap();
    let out = c.json("POST", "/api/v1/auth/logout", Some(token), json!({})).await;
    let clear = out.headers["set-cookie"].to_str().unwrap();
    assert!(clear.contains("Max-Age=0") && clear.contains("; Secure"), "{clear}");
    // Only an explicit opt-out drops it.
    let c = Client::with(Config { secure_cookies: false, ..Config::default() }).await;
    let r = c.json("POST", "/api/v1/auth/signup", None, body).await;
    assert!(!r.headers["set-cookie"].to_str().unwrap().contains("Secure"));
}

fn assert_hardened(r: &Res, what: &str) {
    assert_eq!(r.headers["x-content-type-options"], "nosniff", "{what}");
    assert_eq!(r.headers["x-frame-options"], "DENY", "{what}");
    assert_eq!(r.headers["referrer-policy"], "strict-origin-when-cross-origin", "{what}");
    assert!(r.headers.contains_key("content-security-policy"), "{what}");
    assert_eq!(r.headers["cross-origin-opener-policy"], "same-origin", "{what}");
    assert_eq!(r.headers["cross-origin-resource-policy"], "same-origin", "{what}");
    assert_eq!(r.headers["x-permitted-cross-domain-policies"], "none", "{what}");
    let features = r.headers["permissions-policy"].to_str().unwrap();
    assert!(features.contains("camera=()") && features.contains("microphone=()") && features.contains("geolocation=()"), "{what}: {features}");
    // Plain HTTP: telling the browser to insist on HTTPS would lock out localhost.
    assert!(!r.headers.contains_key("strict-transport-security"), "{what}");
}

#[tokio::test]
async fn every_response_carries_security_headers() {
    let dir = tempfile::tempdir().unwrap();
    let index = "<!doctype html><script>\n  window.x = 1;\n</script><script type=\"module\" src=\"/app.js\"></script>";
    std::fs::write(dir.path().join("index.html"), index).unwrap();
    let c = Client::with(Config { studio_dir: Some(dir.path().into()), ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;

    // API responses, success and error, allow nothing and can't be framed.
    for (r, what) in [
        (c.get("/api/v1/me", &token).await, "me"),
        (c.send(Request::get("/api/v1/me").body(Body::empty()).unwrap()).await, "401"),
        (c.send(Request::get("/api/nope").body(Body::empty()).unwrap()).await, "404"),
        (c.send(Request::get("/healthz").body(Body::empty()).unwrap()).await, "healthz"),
    ] {
        assert_hardened(&r, what);
        assert_eq!(r.headers["content-security-policy"], "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'", "{what}");
    }
    // What the API says about an account is never stored by the browser.
    assert_eq!(c.get("/api/v1/me", &token).await.headers["cache-control"], "no-store");

    // The studio page: its own scripts, wasm, its inline script by hash; no eval, no framing.
    let page = c.send(Request::get("/courses/x/edit").body(Body::empty()).unwrap()).await;
    assert_hardened(&page, "studio");
    let csp = page.headers["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("script-src 'self' 'wasm-unsafe-eval' 'sha256-71QSeJao7s9f8QkiGAobKfw51kYcHKHfLxA3M+VbI04=';"), "{csp}");
    assert!(csp.contains("frame-ancestors 'none'") && csp.contains("object-src 'none'"), "{csp}");
    assert!(csp.contains("frame-src https://www.youtube-nocookie.com https://player.vimeo.com"), "{csp}");
    assert!(!csp.contains("'unsafe-eval'"), "{csp}");
    let script_src = csp.split(';').find(|d| d.trim().starts_with("script-src")).unwrap();
    assert!(!script_src.contains("'unsafe-inline'"), "{csp}");

    // Downloads keep their own sandbox policy.
    let up = c.send(authed("POST", &format!("/api/v1/tenants/{t}/assets?name=a.svg"), &token, Some("image/svg+xml"), "<svg/>")).await;
    let file = c.get(&format!("/api/v1/tenants/{t}/assets/{}/content", up.body["id"].as_str().unwrap()), &token).await;
    assert_hardened(&file, "asset");
    assert!(file.headers["content-security-policy"].to_str().unwrap().starts_with("sandbox"));
    // Files keep their own cache rule; they are revalidated by ETag.
    assert_ne!(file.headers["cache-control"], "no-store");
}

#[tokio::test]
async fn behind_https_browsers_are_told_to_insist_on_it() {
    let c = Client::with(Config { public_url: "https://scormcraft.example.com".into(), ..Config::default() }).await;
    for path in ["/healthz", "/api/v1/me", "/api/nope"] {
        let r = c.send(Request::get(path).body(Body::empty()).unwrap()).await;
        assert_eq!(r.headers["strict-transport-security"], "max-age=63072000; includeSubDomains", "{path}");
    }
}

// --- Voiceover -------------------------------------------------------------

/// The Kokoro model directory, named by `SCORMCRAFT_KOKORO_DIR`; the
/// tests that need it skip when it is unset.
fn kokoro_dir() -> Option<std::path::PathBuf> {
    let Some(dir) = std::env::var_os("SCORMCRAFT_KOKORO_DIR").map(std::path::PathBuf::from) else {
        eprintln!("skipping: set SCORMCRAFT_KOKORO_DIR to a Kokoro model directory");
        return None;
    };
    if dir.join("model.onnx").is_file() {
        Some(dir)
    } else {
        eprintln!("skipping: no Kokoro model in {} (set SCORMCRAFT_KOKORO_DIR)", dir.display());
        None
    }
}

#[tokio::test]
async fn voiceover_without_kokoro_says_so() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;

    let voices = c.get(&format!("/api/v1/tenants/{t}/voiceover/voices"), &token).await;
    assert_eq!(voices.status, StatusCode::OK);
    assert_eq!(voices.body, json!({ "available": false, "voices": [] }));

    let generate = format!("/api/v1/tenants/{t}/voiceover/generate");
    let r = c.json("POST", &generate, Some(&token), json!({ "text": "Hello there.", "voice": "af_heart" })).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(r.body["error"], "unavailable");
    assert_eq!(r.body["message"], "Kokoro isn't installed on this server");

    // Signed out, it is still a sign-in problem first.
    let anon = c.json("POST", &generate, None, json!({ "text": "Hello.", "voice": "af_heart" })).await;
    assert_eq!(anon.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_kokoro_folder_without_the_model_is_not_available() {
    let empty = tempfile::tempdir().unwrap();
    let c = Client::with(Config { kokoro_dir: Some(empty.path().into()), ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let voices = c.get(&format!("/api/v1/tenants/{t}/voiceover/voices"), &token).await;
    assert_eq!(voices.body, json!({ "available": false, "voices": [] }));
    let r = c.json("POST", &format!("/api/v1/tenants/{t}/voiceover/generate"), Some(&token), json!({ "text": "Hi.", "voice": "af_heart" })).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(r.body["message"], "Kokoro isn't installed on this server");
}

#[tokio::test]
async fn a_viewer_cannot_generate_a_voiceover() {
    let c = Client::new().await;
    let (owner, t) = c.signup("ada@example.com", "Acme").await;
    let (viewer, _) = c.signup("val@example.com", "Val's Org").await;
    join(&c, &owner, &t, "val@example.com", "viewer", &viewer).await;
    let r = c.json("POST", &format!("/api/v1/tenants/{t}/voiceover/generate"), Some(&viewer), json!({ "text": "Hi.", "voice": "af_heart" })).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // Viewers can still see which voices exist.
    assert_eq!(c.get(&format!("/api/v1/tenants/{t}/voiceover/voices"), &viewer).await.status, StatusCode::OK);
}

#[tokio::test]
async fn generates_a_voiceover_and_stores_it_as_an_asset() {
    let Some(dir) = kokoro_dir() else { return };
    let c = Client::with(Config { kokoro_dir: Some(dir), ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;

    let voices = c.get(&format!("/api/v1/tenants/{t}/voiceover/voices"), &token).await;
    assert_eq!(voices.body["available"], true);
    let heart = voices.body["voices"].as_array().unwrap().iter().find(|v| v["id"] == "af_heart").expect("af_heart is listed");
    assert_eq!(*heart, json!({ "id": "af_heart", "name": "Heart", "language": "American English", "locale": "en-US", "gender": "female" }));

    let generate = format!("/api/v1/tenants/{t}/voiceover/generate");
    let r = c
        .json("POST", &generate, Some(&token), json!({ "text": "Welcome to the course. Take your time, and ask if you are stuck.", "voice": "af_heart", "speed": 1.1 }))
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert!(r.headers["location"].to_str().unwrap().contains(&format!("/tenants/{t}/assets/")));

    let asset = &r.body["asset"];
    assert_eq!(asset["mimeType"], "audio/wav");
    assert_eq!(asset["type"], "audio");
    assert_eq!(asset["tags"], json!(["voiceover"]));
    assert_eq!(asset["name"], "Voiceover - Welcome to the course. Take your");
    assert_eq!(r.body["src"], asset["path"]);
    assert!(r.body["src"].as_str().unwrap().ends_with(".wav"));

    let duration = r.body["durationMs"].as_u64().unwrap();
    let sentences = r.body["sentences"].as_array().unwrap();
    assert_eq!(sentences.len(), 2);
    assert_eq!(sentences[0]["text"], "Welcome to the course.");
    assert_eq!(sentences[0]["startMs"], 0);
    assert!(sentences[0]["endMs"].as_u64().unwrap() < sentences[1]["startMs"].as_u64().unwrap());
    assert_eq!(sentences[1]["endMs"].as_u64().unwrap(), duration);

    // The stored file is the recording, 16-bit mono at 24 kHz.
    let id = asset["id"].as_str().unwrap();
    let wav = c.get(&format!("/api/v1/tenants/{t}/assets/{id}/content"), &token).await;
    assert_eq!(&wav.bytes[0..4], b"RIFF");
    assert_eq!(wav.headers["content-type"], "audio/wav");
    let samples = (wav.bytes.len() - 44) / 2;
    assert_eq!(samples as u64 * 1000 / 24_000, duration);
}

#[tokio::test]
async fn voiceover_requests_are_checked() {
    let Some(dir) = kokoro_dir() else { return };
    let c = Client::with(Config { kokoro_dir: Some(dir), ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let generate = format!("/api/v1/tenants/{t}/voiceover/generate");
    let check = |body: Value, path: &'static str| {
        let (c, generate, token) = (&c, &generate, &token);
        async move {
            let r = c.json("POST", generate, Some(token), body).await;
            assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{:?}", r.body);
            assert_eq!(r.body["issues"][0]["path"], path);
        }
    };
    check(json!({ "text": "   ", "voice": "af_heart" }), "/text").await;
    check(json!({ "text": "Hi.", "voice": "af_heart", "speed": 3.0 }), "/speed").await;
    check(json!({ "text": "Hi.", "voice": "../af_heart" }), "/voice").await;
    check(json!({ "text": "Hi.", "voice": "zf_xiaobei" }), "/voice").await;
    check(json!({ "text": "a".repeat(50_001), "voice": "af_heart" }), "/text").await;
    let malformed = c.json("POST", &generate, Some(&token), json!({ "voice": "af_heart" })).await;
    assert_eq!(malformed.status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// A built player's folder with fake files, as `dx build` lays one out.
fn fake_player() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    std::fs::write(dir.path().join("index.html"), "<html><head></head><body><script src=\"/./assets/p.js\"></script></body></html>").unwrap();
    std::fs::write(dir.path().join("assets/p.js"), "// player").unwrap();
    std::fs::write(dir.path().join(".DS_Store"), "junk").unwrap();
    dir
}

fn unzip(bytes: &[u8]) -> std::collections::BTreeMap<String, Vec<u8>> {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut f = zip.by_index(i).unwrap();
            let mut data = Vec::new();
            f.read_to_end(&mut data).unwrap();
            (f.name().unwrap().into_owned(), data)
        })
        .collect()
}

#[tokio::test]
async fn exports_a_course_as_a_scorm_package_that_imports_back() {
    let player = fake_player();
    let c = Client::with(Config { player_dir: Some(player.path().into()), ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let up = c.send(authed("POST", &format!("/api/v1/tenants/{t}/assets?name=vo.wav"), &token, Some("audio/wav"), "RIFF....WAVE")).await;
    assert_eq!(up.status, StatusCode::CREATED, "{:?}", up.body);
    let media = up.body["path"].as_str().unwrap().to_owned();
    let mut body = course();
    body["scenes"][0]["slides"][0]["audio"] = json!({ "src": { "en": media } });
    body["scenes"][0]["slides"][0]["name"] = json!("Welcome");
    assert_eq!(c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&token), body).await.status, StatusCode::CREATED);

    for (format, version) in [("scorm12", scormcraft_scorm::ScormVersion::V12), ("scorm2004", scormcraft_scorm::ScormVersion::V2004)] {
        let r = c.get(&format!("/api/v1/tenants/{t}/courses/{}/export?format={format}", id(1)), &token).await;
        assert_eq!(r.status, StatusCode::OK, "{format}");
        assert_eq!(r.headers["content-type"], "application/zip");
        assert_eq!(r.headers["content-disposition"], format!("attachment; filename=\"Safety-101-{format}.zip\""));
        assert_eq!(r.headers["content-length"].to_str().unwrap().parse::<usize>().unwrap(), r.bytes.len());

        let files = unzip(&r.bytes);
        let name = media.strip_prefix("media/").unwrap();
        for f in ["imsmanifest.xml", "index.html", "assets/p.js", "scormcraft/course.json", &format!("scormcraft/media/{name}")] {
            assert!(files.contains_key(f), "{f} in {:?}", files.keys());
        }
        assert!(!files.contains_key(".DS_Store"));
        assert_eq!(files[&format!("scormcraft/media/{name}")], b"RIFF....WAVE");
        assert!(String::from_utf8_lossy(&files["index.html"]).contains("src=\"./assets/p.js\""));

        let imported = scormcraft_scorm::import(&r.bytes).unwrap();
        assert_eq!(imported.kind, scormcraft_scorm::ImportKind::Lossless);
        assert_eq!(imported.scorm_version, Some(version));
        assert_eq!(imported.course.slides().count(), 1);
        assert_eq!(imported.assets.len(), 1);
        assert_eq!(imported.assets[0].bytes, b"RIFF....WAVE");
    }
}

#[tokio::test]
async fn export_needs_a_player_build_and_a_format() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&token), course()).await;
    let uri = format!("/api/v1/tenants/{t}/courses/{}/export", id(1));

    let unconfigured = c.get(&format!("{uri}?format=scorm12"), &token).await;
    assert_eq!(unconfigured.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(unconfigured.body["error"], "unavailable");
    let message = unconfigured.body["message"].as_str().unwrap();
    assert!(message.contains("no course player") && message.contains("runs this server"), "{message}");
    assert!(!message.contains("SCORMCRAFT_PLAYER_DIR"), "no setting names on screen: {message}");

    let missing = tempfile::tempdir().unwrap();
    let c = Client::with(Config { player_dir: Some(missing.path().join("nope")), ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&token), course()).await;
    let uri = format!("/api/v1/tenants/{t}/courses/{}/export", id(1));
    assert_eq!(c.get(&format!("{uri}?format=scorm12"), &token).await.status, StatusCode::SERVICE_UNAVAILABLE);

    // The desktop app words it for the person using it, with nothing to configure.
    let c = Client::with(Config { desktop: true, ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&token), course()).await;
    let r = c.get(&format!("/api/v1/tenants/{t}/courses/{}/export?format=scorm12", id(1)), &token).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        r.body["message"],
        "This copy of SCORMCraft is missing its course player, so it can't export. Download SCORMCraft again from tryscormcraft.com."
    );

    let empty = tempfile::tempdir().unwrap();
    let c = Client::with(Config { player_dir: Some(empty.path().into()), ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&token), course()).await;
    let uri = format!("/api/v1/tenants/{t}/courses/{}/export", id(1));
    let r = c.get(&format!("{uri}?format=scorm12"), &token).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    let m = r.body["message"].as_str().unwrap();
    assert!(m.contains("no course player") && !m.contains("index.html") && !m.contains("SCORMCRAFT_PLAYER_DIR"), "{m}");

    let player = fake_player();
    let c = Client::with(Config { player_dir: Some(player.path().into()), ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&token), course()).await;
    let uri = format!("/api/v1/tenants/{t}/courses/{}/export", id(1));
    for bad in ["", "?format=scorm", "?format=SCORM12", "?format=cmi5"] {
        let r = c.get(&format!("{uri}{bad}"), &token).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert_eq!(r.body["issues"][0]["path"], "/format");
    }
    let gone = c.get(&format!("/api/v1/tenants/{t}/courses/{}/export?format=scorm12", id(99)), &token).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn export_follows_who_may_view_the_course() {
    let player = fake_player();
    let c = Client::with(Config { player_dir: Some(player.path().into()), ..Config::default() }).await;
    let (owner, t) = c.signup("ada@example.com", "Acme").await;
    let (viewer, _) = c.signup("val@example.com", "Val's Org").await;
    let (outsider, _) = c.signup("out@example.com", "Elsewhere").await;
    c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&owner), course()).await;
    join(&c, &owner, &t, "val@example.com", "viewer", &viewer).await;
    let uri = format!("/api/v1/tenants/{t}/courses/{}/export?format=scorm2004", id(1));

    assert_eq!(c.get(&uri, &viewer).await.status, StatusCode::OK);
    assert_eq!(c.get(&uri, &outsider).await.status, StatusCode::NOT_FOUND);
    let anon = c.send(Request::get(&uri).body(Body::empty()).unwrap()).await;
    assert_eq!(anon.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_course_exports_as_a_website() {
    let player = fake_player();
    let c = Client::with(Config { player_dir: Some(player.path().into()), ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&token), course()).await;
    let r = c.get(&format!("/api/v1/tenants/{t}/courses/{}/export?format=web", id(1)), &token).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.headers["content-disposition"].to_str().unwrap().contains("-web.zip"));
    let files = unzip(&r.bytes);
    assert!(files.contains_key("index.html") && files.contains_key("scormcraft/course.json"), "{:?}", files.keys());
    assert!(!files.contains_key("imsmanifest.xml"));
}

/// A small theme pack: a font, a picture, and two templates.
fn theme_zip(id: &str, version: &str) -> Vec<u8> {
    let png: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
        0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00,
        0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let block = |n: u32, rest: Value| {
        let mut b = json!({ "id": format!("text-{n:08x}-0000-4000-8000-000000000000"), "type": "text",
            "position": { "x": 10, "y": 10 }, "size": { "width": 400, "height": 80 }, "content": { "en": "<p>Title</p>" },
            "style": { "color": "var(--pd-text)", "fontFamily": "var(--pd-font-heading)" } });
        b.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
        b
    };
    let pack = json!({
        "scormcraftThemePack": 1, "id": id, "name": "Test Pack", "version": version, "description": "For tests.",
        "theme": { "id": id, "name": "Test Pack", "colors": { "accent": "#f4a259", "palette": { "tint": "#fff1e6" } },
                   "fonts": { "heading": "Test Sans", "body": "Test Sans" } },
        "colorways": [{ "id": "housing", "name": "Housing", "palette": { "accent": "#2a9d8f", "tint": "#e0f4f1" } }],
        "fonts": [{ "id": "00000009-0000-4000-8000-000000000000", "family": "Test Sans", "source": "uploaded",
                    "weights": ["400", "700"], "url": "fonts/TestSans.woff2" }],
        "templates": [
            { "id": "cover", "name": "Cover", "category": "cover", "slide": {
                "id": "00000001-0000-4000-8000-000000000000", "name": "Cover", "type": "content",
                "background": { "color": "var(--pd-tint)" },
                "blocks": [
                    block(1, json!({})),
                    { "id": "image-00000002-0000-4000-8000-000000000000", "type": "image", "src": "media/dot.png", "alt": { "en": "" },
                      "position": { "x": 500, "y": 10 }, "size": { "width": 50, "height": 50 } }
                ],
                "triggers": [{ "id": "00000003-0000-4000-8000-000000000000",
                    "event": { "type": "click", "targetId": "text-00000001-0000-4000-8000-000000000000" },
                    "actions": [{ "type": "goToSlide", "slideId": "00000001-0000-4000-8000-000000000000" }] }]
            } },
            { "id": "quiz", "name": "Check", "category": "quiz", "slide": {
                "id": "00000004-0000-4000-8000-000000000000", "name": "Check", "type": "quiz",
                "blocks": [block(5, json!({}))],
                "question": { "id": "00000006-0000-4000-8000-000000000000", "prompt": { "en": "Pick one" }, "type": "true-false", "correctAnswer": true }
            } }
        ]
    });
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    let opts = zip::write::SimpleFileOptions::default();
    for (name, bytes) in [
        ("theme.json", pack.to_string().into_bytes()),
        ("fonts/TestSans.woff2", [b"wOF2".as_slice(), &[0u8; 40]].concat()),
        ("media/dot.png", png.to_vec()),
        (".DS_Store", vec![0]),
    ] {
        use std::io::Write;
        zip.start_file(name, opts).unwrap();
        zip.write_all(&bytes).unwrap();
    }
    zip.finish().unwrap();
    out.into_inner()
}

async fn import_theme(c: &Client, token: &str, t: &str, body: impl Into<Body>) -> Res {
    c.send(authed("POST", &format!("/api/v1/tenants/{t}/themes"), token, Some("application/zip"), body)).await
}

#[tokio::test]
async fn the_starter_pack_in_the_docs_imports() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let manifest = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/themes/starter/theme.json")).unwrap();
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    zip.start_file("theme.json", zip::write::SimpleFileOptions::default()).unwrap();
    std::io::Write::write_all(&mut zip, &manifest).unwrap();
    zip.finish().unwrap();
    let r = import_theme(&c, &token, &t, out.into_inner()).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(r.body["pack"]["id"], "starter");
    assert_eq!(r.body["pack"]["templates"].as_array().unwrap().len(), 7);
}

#[tokio::test]
async fn imports_a_theme_pack_and_serves_its_fonts_and_pictures() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let r = import_theme(&c, &token, &t, theme_zip("test-pack", "1.0.0")).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    assert_eq!(r.headers["location"], format!("/api/v1/tenants/{t}/themes/test-pack").as_str());
    assert_eq!(r.body["builtin"], false);
    let pack = &r.body["pack"];
    assert_eq!(pack["name"], "Test Pack");
    assert_eq!(pack["templates"].as_array().unwrap().len(), 2);

    // The zip's paths were swapped for uploaded assets, and those are served.
    let font_url = pack["fonts"][0]["url"].as_str().unwrap();
    assert!(font_url.starts_with("media/") && font_url.ends_with(".woff2"), "{font_url}");
    let image = pack["templates"][0]["slide"]["blocks"][1]["src"].as_str().unwrap();
    assert!(image.starts_with("media/") && image.ends_with(".png"), "{image}");
    let font = c.get(&format!("/api/v1/tenants/{t}/{font_url}"), &token).await;
    assert_eq!((font.status, font.headers["content-type"].to_str().unwrap()), (StatusCode::OK, "font/woff2"));
    let png = c.get(&format!("/api/v1/tenants/{t}/{image}"), &token).await;
    assert_eq!(png.headers["content-type"], "image/png");

    // Both files are assets tagged with the pack; junk in the zip isn't kept.
    let assets = c.get(&format!("/api/v1/tenants/{t}/assets"), &token).await;
    let items = assets.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{items:?}");
    assert!(items.iter().all(|a| a["tags"][0] == "theme:test-pack"));

    let one = c.get(&format!("/api/v1/tenants/{t}/themes/test-pack"), &token).await;
    assert_eq!(one.body["pack"], r.body["pack"]);
    let list = c.get(&format!("/api/v1/tenants/{t}/themes"), &token).await;
    assert_eq!(list.status, StatusCode::OK);
    assert!(list.body["items"].as_array().unwrap().iter().any(|p| p["pack"]["id"] == "test-pack"));
    // The stored template slide still passes the course's own checks.
    let slide: scormcraft_core::schema::Slide = serde_json::from_value(pack["templates"][0]["slide"].clone()).unwrap();
    assert!(scormcraft_core::Validate::check(&slide).is_ok());
}

#[tokio::test]
async fn a_newer_version_replaces_a_pack_and_an_old_one_does_not() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    assert_eq!(import_theme(&c, &token, &t, theme_zip("test-pack", "1.0.0")).await.status, StatusCode::CREATED);
    for same_or_older in ["1.0.0", "0.9.0"] {
        let r = import_theme(&c, &token, &t, theme_zip("test-pack", same_or_older)).await;
        assert_eq!((r.status, r.body["error"].as_str()), (StatusCode::CONFLICT, Some("already_exists")), "{same_or_older}");
    }
    let newer = import_theme(&c, &token, &t, theme_zip("test-pack", "1.2.0")).await;
    assert_eq!(newer.status, StatusCode::CREATED, "{:?}", newer.body);
    let list = c.get(&format!("/api/v1/tenants/{t}/themes"), &token).await;
    let mine: Vec<_> = list.body["items"].as_array().unwrap().iter().filter(|p| p["pack"]["id"] == "test-pack").collect();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0]["pack"]["version"], "1.2.0");
}

/// A zip of `(path, bytes)` pairs.
fn zip_of(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    use std::io::Write;
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    for (name, bytes) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    out.into_inner()
}

/// The test pack's zip with its manifest edited by `edit`.
fn theme_zip_edited(edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let full = scormcraft_theme_packs::Package::from_zip(&theme_zip("test-pack", "1.0.0")).unwrap();
    let mut manifest = serde_json::to_value(&full.pack).unwrap();
    edit(&mut manifest);
    zip_of(&[
        ("theme.json", manifest.to_string().into_bytes()),
        ("fonts/TestSans.woff2", full.files["fonts/TestSans.woff2"].clone()),
        ("media/dot.png", full.files["media/dot.png"].clone()),
    ])
}

#[tokio::test]
async fn a_bad_theme_pack_is_refused_with_issues_and_nothing_is_kept() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let not_zip = import_theme(&c, &token, &t, "just text").await;
    assert_eq!((not_zip.status, not_zip.body["error"].as_str()), (StatusCode::BAD_REQUEST, Some("malformed")));

    // A colour with a fallback isn't a colour; the issue says which template.
    let r = import_theme(&c, &token, &t, theme_zip_edited(|v| v["templates"][0]["slide"]["blocks"][0]["style"]["color"] = json!("var(--pd-text, red)"))).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{:?}", r.body);
    assert!(r.body["issues"].to_string().contains("/templates/0/slide"), "{:?}", r.body["issues"]);

    // A trigger aimed at a block that isn't on the slide is caught by the course's own checks.
    let r = import_theme(&c, &token, &t, theme_zip_edited(|v| v["templates"][0]["slide"]["triggers"][0]["event"]["targetId"] = json!("00000009-0000-4000-8000-0000000000ff"))).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{:?}", r.body);
    assert!(r.body["issues"].to_string().contains("/templates/0/slide/triggers"), "{:?}", r.body["issues"]);

    // A picture the pack uses but doesn't hold.
    let full = scormcraft_theme_packs::Package::from_zip(&theme_zip("test-pack", "1.0.0")).unwrap();
    let missing = zip_of(&[("theme.json", full.pack.to_json().into_bytes()), ("fonts/TestSans.woff2", full.files["fonts/TestSans.woff2"].clone())]);
    let r = import_theme(&c, &token, &t, missing).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.body["issues"].to_string().contains("media/dot.png is used but isn't in the zip"), "{:?}", r.body);

    // A font the pack takes from Google.
    let r = import_theme(&c, &token, &t, theme_zip_edited(|v| v["fonts"][0]["source"] = json!("google"))).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{:?}", r.body);

    assert!(c.get(&format!("/api/v1/tenants/{t}/assets"), &token).await.body["items"].as_array().unwrap().is_empty(), "a refused pack uploads nothing");
    let list = c.get(&format!("/api/v1/tenants/{t}/themes"), &token).await;
    assert!(!list.body["items"].as_array().unwrap().iter().any(|p| p["pack"]["id"] == "test-pack"));
}

#[tokio::test]
async fn theme_packs_follow_roles_and_tenants() {
    let c = Client::new().await;
    let (owner, t) = c.signup("ada@example.com", "Acme").await;
    let (viewer, _) = c.signup("val@example.com", "Val's Org").await;
    let (other, other_t) = c.signup("olu@example.com", "Other").await;
    join(&c, &owner, &t, "val@example.com", "viewer", &viewer).await;
    assert_eq!(import_theme(&c, &owner, &t, theme_zip("test-pack", "1.0.0")).await.status, StatusCode::CREATED);

    // A viewer reads but can neither import nor delete.
    assert_eq!(c.get(&format!("/api/v1/tenants/{t}/themes/test-pack"), &viewer).await.status, StatusCode::OK);
    assert_eq!(import_theme(&c, &viewer, &t, theme_zip("other-pack", "1.0.0")).await.status, StatusCode::FORBIDDEN);
    let del = c.send(authed("DELETE", &format!("/api/v1/tenants/{t}/themes/test-pack"), &viewer, None, Body::empty())).await;
    assert_eq!(del.status, StatusCode::FORBIDDEN);

    // Another organisation sees nothing of it; and no one without a session.
    assert_eq!(c.get(&format!("/api/v1/tenants/{t}/themes"), &other).await.status, StatusCode::NOT_FOUND);
    let own = c.get(&format!("/api/v1/tenants/{other_t}/themes/test-pack"), &other).await;
    assert_eq!(own.status, StatusCode::NOT_FOUND);
    let anon = c.send(Request::get(format!("/api/v1/tenants/{t}/themes")).body(Body::empty()).unwrap()).await;
    assert_eq!(anon.status, StatusCode::UNAUTHORIZED);

    // Deleting a pack keeps its assets, so courses themed with it keep their fonts.
    let del = c.send(authed("DELETE", &format!("/api/v1/tenants/{t}/themes/test-pack"), &owner, None, Body::empty())).await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);
    assert_eq!(c.get(&format!("/api/v1/tenants/{t}/themes/test-pack"), &owner).await.status, StatusCode::NOT_FOUND);
    assert_eq!(c.get(&format!("/api/v1/tenants/{t}/assets"), &owner).await.body["items"].as_array().unwrap().len(), 2);
}

/// A client whose built-in packs are the one at `version`, and what it holds.
async fn client_with_builtin(version: &str) -> Client {
    let built_in = scormcraft_theme_packs::Package::from_zip(&theme_zip("shipped", version)).unwrap();
    let db = Database::in_memory().await.unwrap();
    let media = tempfile::tempdir().unwrap();
    let state = AppState::new(db, Arc::new(LocalBlobStore::new(media.path())), Config { signup: scormcraft_server::Signup::Open, ..Config::default() }).with_builtin_packs(vec![built_in]);
    Client { app: app(state), _media: media }
}

#[tokio::test]
async fn built_in_packs_are_installed_per_organisation() {
    let c = client_with_builtin("1.0.0").await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let (other, other_t) = c.signup("olu@example.com", "Other").await;

    // The first read installs the pack and its files for this organisation only.
    assert!(c.get(&format!("/api/v1/tenants/{t}/assets"), &token).await.body["items"].as_array().unwrap().is_empty());
    let list = c.get(&format!("/api/v1/tenants/{t}/themes"), &token).await;
    let items = list.body["items"].as_array().unwrap();
    assert_eq!((items.len(), items[0]["builtin"].clone(), items[0]["pack"]["id"].clone()), (1, json!(true), json!("shipped")));
    let font_url = items[0]["pack"]["fonts"][0]["url"].as_str().unwrap();
    assert_eq!(c.get(&format!("/api/v1/tenants/{t}/{font_url}"), &token).await.status, StatusCode::OK);
    assert_eq!(c.get(&format!("/api/v1/tenants/{t}/assets"), &token).await.body["items"].as_array().unwrap().len(), 2);
    assert!(c.get(&format!("/api/v1/tenants/{other_t}/assets"), &other).await.body["items"].as_array().unwrap().is_empty());

    // Listing again (or reading one) installs nothing more.
    let one = c.get(&format!("/api/v1/tenants/{t}/themes/shipped"), &token).await;
    assert_eq!(one.body["builtin"], true);
    assert_eq!(c.get(&format!("/api/v1/tenants/{t}/themes"), &token).await.body["items"].as_array().unwrap().len(), 1);
    assert_eq!(c.get(&format!("/api/v1/tenants/{t}/assets"), &token).await.body["items"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_deleted_built_in_pack_stays_deleted() {
    let db = Database::in_memory().await.unwrap();
    let media = tempfile::tempdir().unwrap();
    let blobs: Arc<dyn scormcraft_store::BlobStore> = Arc::new(LocalBlobStore::new(media.path()));
    let c = build(&db, &blobs, shipped("1.0.0"));
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let (other, other_t) = c.signup("olu@example.com", "Other").await;
    let themes = format!("/api/v1/tenants/{t}/themes");
    assert_eq!(c.get(&themes, &token).await.body["items"].as_array().unwrap().len(), 1);

    let del = c.send(authed("DELETE", &format!("{themes}/shipped"), &token, None, Body::empty())).await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);
    // Listing or reading doesn't install it again, nor does a build with a newer version.
    assert!(c.get(&themes, &token).await.body["items"].as_array().unwrap().is_empty());
    assert_eq!(c.get(&format!("{themes}/shipped"), &token).await.status, StatusCode::NOT_FOUND);
    let newer = build(&db, &blobs, shipped("2.0.0"));
    assert!(newer.get(&themes, &token).await.body["items"].as_array().unwrap().is_empty());
    // Another organisation still has it.
    assert_eq!(c.get(&format!("/api/v1/tenants/{other_t}/themes"), &other).await.body["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn an_import_replaces_a_built_in_pack_whatever_its_version() {
    let db = Database::in_memory().await.unwrap();
    let media = tempfile::tempdir().unwrap();
    let blobs: Arc<dyn scormcraft_store::BlobStore> = Arc::new(LocalBlobStore::new(media.path()));
    let c = build(&db, &blobs, shipped("2.0.0"));
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    c.get(&format!("/api/v1/tenants/{t}/themes"), &token).await;

    let r = import_theme(&c, &token, &t, theme_zip("shipped", "1.0.0")).await;
    assert_eq!((r.status, r.body["builtin"].clone()), (StatusCode::CREATED, json!(false)));
    // It is the organisation's own now: a newer build leaves it alone.
    let newer = build(&db, &blobs, shipped("3.0.0"));
    let one = newer.get(&format!("/api/v1/tenants/{t}/themes/shipped"), &token).await;
    assert_eq!((one.body["pack"]["version"].clone(), one.body["builtin"].clone()), (json!("1.0.0"), json!(false)));
}

#[tokio::test]
async fn built_in_packs_are_listed_even_to_a_viewer_who_may_not_import() {
    let c = client_with_builtin("1.0.0").await;
    let (owner, t) = c.signup("ada@example.com", "Acme").await;
    let (viewer, _) = c.signup("val@example.com", "Val's Org").await;
    join(&c, &owner, &t, "val@example.com", "viewer", &viewer).await;
    let list = c.get(&format!("/api/v1/tenants/{t}/themes"), &viewer).await;
    assert_eq!(list.body["items"].as_array().unwrap().len(), 1);
}

/// A client on `db` and `blobs` whose built-in packs are `built_in`: one build of the server.
fn build(db: &Database, blobs: &Arc<dyn scormcraft_store::BlobStore>, built_in: Vec<scormcraft_theme_packs::Package>) -> Client {
    let state = AppState::new(db.clone(), blobs.clone(), Config { signup: scormcraft_server::Signup::Open, ..Config::default() }).with_builtin_packs(built_in);
    Client { app: app(state), _media: tempfile::tempdir().unwrap() }
}

fn shipped(version: &str) -> Vec<scormcraft_theme_packs::Package> {
    vec![scormcraft_theme_packs::Package::from_zip(&theme_zip("shipped", version)).unwrap()]
}

#[tokio::test]
async fn a_newer_build_refreshes_the_built_in_packs() {
    let db = Database::in_memory().await.unwrap();
    let media = tempfile::tempdir().unwrap();
    let blobs: Arc<dyn scormcraft_store::BlobStore> = Arc::new(LocalBlobStore::new(media.path()));
    let old = build(&db, &blobs, shipped("1.0.0"));
    let (token, t) = old.signup("ada@example.com", "Acme").await;
    let uri = format!("/api/v1/tenants/{t}/themes/shipped");
    assert_eq!(old.get(&uri, &token).await.body["pack"]["version"], "1.0.0");

    let same = build(&db, &blobs, shipped("1.0.0"));
    same.get(&uri, &token).await;
    assert_eq!(same.get(&format!("/api/v1/tenants/{t}/assets"), &token).await.body["items"].as_array().unwrap().len(), 2, "the same version installs nothing new");

    let newer = build(&db, &blobs, shipped("1.1.0"));
    let one = newer.get(&uri, &token).await;
    assert_eq!((one.body["pack"]["version"].clone(), one.body["builtin"].clone()), (json!("1.1.0"), json!(true)));
}

#[tokio::test]
async fn an_organisations_own_pack_with_a_built_in_id_is_left_alone() {
    let db = Database::in_memory().await.unwrap();
    let media = tempfile::tempdir().unwrap();
    let blobs: Arc<dyn scormcraft_store::BlobStore> = Arc::new(LocalBlobStore::new(media.path()));
    // Imported while the build shipped no pack of that id...
    let before = build(&db, &blobs, vec![]);
    let (token, t) = before.signup("ada@example.com", "Acme").await;
    assert_eq!(import_theme(&before, &token, &t, theme_zip("shipped", "1.0.0")).await.status, StatusCode::CREATED);
    // ...and a later build that ships one neither overwrites nor duplicates it.
    let after = build(&db, &blobs, shipped("2.0.0"));
    let list = after.get(&format!("/api/v1/tenants/{t}/themes"), &token).await;
    let items = list.body["items"].as_array().unwrap();
    assert_eq!((items.len(), items[0]["builtin"].clone(), items[0]["pack"]["version"].clone()), (1, json!(false), json!("1.0.0")));
}

// ---------------------------------------------------------------------------
// Review
// ---------------------------------------------------------------------------

/// A course shared with Grace: (client, outbox, owner token, tenant, link response).
async fn shared() -> (Client, Outbox, String, String, Value) {
    let config = Config { public_url: "https://scormcraft.example.com".into(), ..Config::default() };
    let (c, outbox) = Client::with_mail(config).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    assert_eq!(c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&token), course()).await.status, StatusCode::CREATED);
    let link = c
        .json(
            "POST",
            &format!("/api/v1/tenants/{t}/courses/{}/review-links", id(1)),
            Some(&token),
            json!({ "name": "Grace", "email": "grace@example.com" }),
        )
        .await;
    assert_eq!(link.status, StatusCode::CREATED, "{:?}", link.body);
    (c, outbox, token, t, link.body)
}

#[tokio::test]
async fn a_review_link_is_emailed_and_opens_the_course_as_shared() {
    let (c, outbox, token, t, link) = shared().await;
    let review = link["token"].as_str().unwrap();
    assert_eq!(link["path"], format!("/review/{review}"));
    assert_eq!(link["emailed"], true);
    assert_eq!(link["link"]["revision"], 1);
    let sent = outbox.take();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "grace@example.com");
    assert!(sent[0].subject.contains("Safety 101"), "{}", sent[0].subject);
    assert!(sent[0].text.contains(&format!("https://scormcraft.example.com/review/{review}")), "{}", sent[0].text);

    // Edits after sharing don't reach the reviewer.
    let mut edited = course();
    edited["metadata"]["title"]["en"] = json!("Safety 102");
    let saved = c.json("PUT", &format!("/api/v1/tenants/{t}/courses/{}", id(1)), Some(&token), json!({ "revision": 1, "course": edited })).await;
    assert_eq!(saved.status, StatusCode::OK);

    // No session needed: the token is enough.
    let page = c.send(Request::get(format!("/api/v1/review/{review}")).body(Body::empty()).unwrap()).await;
    assert_eq!(page.status, StatusCode::OK, "{:?}", page.body);
    assert_eq!(page.body["reviewerName"], "Grace");
    assert_eq!(page.body["organization"], "Acme");
    assert_eq!(page.body["sharedBy"], "Ada");
    assert_eq!(page.body["course"]["metadata"]["title"]["en"], "Safety 101");

    let bad = c.send(Request::get(format!("/api/v1/review/{}", "0".repeat(64))).body(Body::empty()).unwrap()).await;
    assert_eq!(bad.status, StatusCode::UNAUTHORIZED);
    assert_eq!(bad.body["error"], "unauthorized");
}

#[tokio::test]
async fn a_review_link_serves_the_shared_courses_files_and_no_others() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let upload = |name: &'static str| {
        let c = &c;
        let token = token.clone();
        let t = t.clone();
        async move {
            let up = c.send(authed("POST", &format!("/api/v1/tenants/{t}/assets?name={name}"), &token, Some("image/png"), PNG)).await;
            assert_eq!(up.status, StatusCode::CREATED, "{:?}", up.body);
            up.body["path"].as_str().unwrap().to_owned()
        }
    };
    let (used, other) = (upload("used.png").await, upload("secret.png").await);
    let mut shared = course();
    shared["scenes"][0]["slides"][0]["blocks"] = json!([{ "id": format!("image-{}", id(9)), "type": "image", "src": used,
        "alt": { "en": "A hat" }, "position": { "x": 0, "y": 0 }, "size": { "width": 100, "height": 100 } }]);
    assert_eq!(c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&token), shared).await.status, StatusCode::CREATED);
    let link = c.json("POST", &format!("/api/v1/tenants/{t}/courses/{}/review-links", id(1)), Some(&token), json!({ "name": "Grace", "email": "grace@example.com" })).await;
    let review = link.body["token"].as_str().unwrap().to_owned();
    let fetch = |path: &str| Request::get(format!("/api/v1/review/{review}/{path}")).body(Body::empty()).unwrap();
    assert_eq!(c.send(fetch(&used)).await.status, StatusCode::OK);
    assert_eq!(c.send(fetch(&other)).await.status, StatusCode::NOT_FOUND, "another file of the organisation");
}

#[tokio::test]
async fn a_reviewer_comment_reaches_the_builders_and_their_reply_reaches_the_reviewer() {
    let (c, outbox, token, t, link) = shared().await;
    outbox.take();
    let review = link["token"].as_str().unwrap();
    let comments = format!("/api/v1/review/{review}/comments");

    let pinned = json!({ "body": "The logo is cut off", "slideId": id(3), "x": 0.9, "y": 0.1 });
    let posted = c.json("POST", &comments, None, pinned).await;
    assert_eq!(posted.status, StatusCode::CREATED, "{:?}", posted.body);
    assert_eq!(posted.body["authorName"], "Grace");
    assert_eq!(posted.body["fromReviewer"], true);
    assert!(posted.body.get("linkId").is_none(), "a reviewer isn't told link ids");
    let sent = outbox.take();
    assert_eq!(sent.iter().map(|e| e.to.as_str()).collect::<Vec<_>>(), ["ada@example.com"]);
    assert!(sent[0].text.contains("The logo is cut off") && sent[0].text.contains("“Welcome”"), "{}", sent[0].text);
    assert!(sent[0].text.contains(&format!("https://scormcraft.example.com/courses/{}", id(1))), "{}", sent[0].text);

    // A slide that isn't in the shared course is refused.
    let stray = c.json("POST", &comments, None, json!({ "body": "Hm", "slideId": id(99) })).await;
    assert_eq!(stray.status, StatusCode::UNPROCESSABLE_ENTITY);

    // The builder sees it, counted as unseen until they look.
    let counts = c.get(&format!("/api/v1/tenants/{t}/comments"), &token).await;
    assert_eq!(counts.body["items"][0]["open"], 1);
    assert_eq!(counts.body["items"][0]["unseen"], 1);
    let all = c.get(&format!("/api/v1/tenants/{t}/courses/{}/comments", id(1)), &token).await;
    let thread = all.body["items"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(all.body["items"][0]["linkId"], link["link"]["id"]);
    let seen = c.json("POST", &format!("/api/v1/tenants/{t}/courses/{}/comments/seen", id(1)), Some(&token), json!({})).await;
    assert_eq!(seen.status, StatusCode::NO_CONTENT);
    assert_eq!(c.get(&format!("/api/v1/tenants/{t}/comments"), &token).await.body["items"][0]["unseen"], 0);

    let reply = json!({ "body": "Fixed in the next version", "parentId": thread });
    let r = c.json("POST", &format!("/api/v1/tenants/{t}/courses/{}/comments", id(1)), Some(&token), reply).await;
    assert_eq!(r.status, StatusCode::CREATED, "{:?}", r.body);
    let sent = outbox.take();
    assert_eq!(sent.iter().map(|e| e.to.as_str()).collect::<Vec<_>>(), ["grace@example.com"]);
    assert!(sent[0].text.contains("Fixed in the next version"));

    // The reviewer sees their thread with the answer.
    let mine = c.send(Request::get(&comments).body(Body::empty()).unwrap()).await;
    let bodies: Vec<&str> = mine.body["items"].as_array().unwrap().iter().map(|c| c["body"].as_str().unwrap()).collect();
    assert_eq!(bodies, ["The logo is cut off", "Fixed in the next version"]);

    let resolved = c
        .json("PUT", &format!("/api/v1/tenants/{t}/courses/{}/comments/{thread}/resolved", id(1)), Some(&token), json!({ "resolved": true }))
        .await;
    assert_eq!(resolved.status, StatusCode::OK);
    assert!(resolved.body["resolvedAt"].is_string());
    assert_eq!(c.get(&format!("/api/v1/tenants/{t}/comments"), &token).await.body["items"][0]["open"], 0);
}

#[tokio::test]
async fn a_withdrawn_link_stops_working_and_renewing_issues_a_new_one() {
    let (c, outbox, token, t, link) = shared().await;
    outbox.take();
    let old = link["token"].as_str().unwrap();
    let at = format!("/api/v1/tenants/{t}/courses/{}/review-links/{}", id(1), link["link"]["id"].as_str().unwrap());
    let get = |tok: &str| Request::get(format!("/api/v1/review/{tok}")).body(Body::empty()).unwrap();

    assert_eq!(c.json("DELETE", &at, Some(&token), json!({})).await.status, StatusCode::NO_CONTENT);
    assert_eq!(c.send(get(old)).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(c.get(&at, &token).await.body["live"], false);

    let renewed = c.json("POST", &format!("{at}/renew"), Some(&token), json!({ "expiresInDays": 7 })).await;
    assert_eq!(renewed.status, StatusCode::OK, "{:?}", renewed.body);
    let new = renewed.body["token"].as_str().unwrap();
    assert_ne!(new, old);
    assert_eq!(c.send(get(old)).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(c.send(get(new)).await.status, StatusCode::OK);
    assert_eq!(outbox.take().len(), 1, "the new link is emailed");

    let too_long = c.json("POST", &format!("{at}/renew"), Some(&token), json!({ "expiresInDays": 400 })).await;
    assert_eq!(too_long.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn only_roles_that_publish_can_share_and_viewers_cannot_comment() {
    let (c, _outbox, owner, t, _) = shared().await;
    let (viewer, _) = c.signup("val@example.com", "Val's").await;
    join(&c, &owner, &t, "val@example.com", "viewer", &viewer).await;
    let links = format!("/api/v1/tenants/{t}/courses/{}/review-links", id(1));
    assert_eq!(c.get(&links, &viewer).await.status, StatusCode::FORBIDDEN);
    let share = c.json("POST", &links, Some(&viewer), json!({ "name": "X", "email": "x@example.com" })).await;
    assert_eq!(share.status, StatusCode::FORBIDDEN);
    let comment = c.json("POST", &format!("/api/v1/tenants/{t}/courses/{}/comments", id(1)), Some(&viewer), json!({ "body": "Hi" })).await;
    assert_eq!(comment.status, StatusCode::FORBIDDEN);
    assert_eq!(c.get(&format!("/api/v1/tenants/{t}/courses/{}/comments", id(1)), &viewer).await.status, StatusCode::OK);

    // Another organisation can't see the course's links at all.
    let (stranger, _) = c.signup("eve@example.com", "Eve's").await;
    assert_eq!(c.get(&links, &stranger).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn without_email_the_link_is_made_but_not_sent() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&token), course()).await;
    let link = c
        .json("POST", &format!("/api/v1/tenants/{t}/courses/{}/review-links", id(1)), Some(&token), json!({ "name": "Grace", "email": "grace@example.com" }))
        .await;
    assert_eq!(link.status, StatusCode::CREATED);
    assert_eq!(link.body["emailed"], false);
}

#[tokio::test]
async fn review_comments_are_rate_limited_per_link() {
    let limits = scormcraft_server::Limits { review_comment_per_link: Rate::new(2, Duration::from_secs(3600)), ..Default::default() };
    let (c, _outbox) = Client::with_mail(Config { limits, ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&token), course()).await;
    let link = c
        .json("POST", &format!("/api/v1/tenants/{t}/courses/{}/review-links", id(1)), Some(&token), json!({ "name": "Grace", "email": "grace@example.com" }))
        .await;
    let comments = format!("/api/v1/review/{}/comments", link.body["token"].as_str().unwrap());
    for _ in 0..2 {
        assert_eq!(c.json("POST", &comments, None, json!({ "body": "Hi" })).await.status, StatusCode::CREATED);
    }
    let third = c.json("POST", &comments, None, json!({ "body": "Hi" })).await;
    assert_eq!(third.status, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn members_are_listed_invited_by_email_and_removed() {
    let config = Config { public_url: "https://scormcraft.example.com".into(), ..Config::default() };
    let (c, outbox) = Client::with_mail(config).await;
    let (owner, t) = c.signup("ada@example.com", "Acme").await;
    let (bob, _) = c.signup("bob@example.com", "Bob's").await;
    outbox.take();
    let members = format!("/api/v1/tenants/{t}/members");

    // Inviting someone emails them their link, account or not.
    let cy = c.json("POST", &members, Some(&owner), json!({ "email": "cy@example.com", "role": "reviewer" })).await;
    assert_eq!((cy.status, cy.body["emailed"].clone()), (StatusCode::CREATED, json!(true)));
    join(&c, &owner, &t, "bob@example.com", "author", &bob).await;
    let sent = outbox.take();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].to, "cy@example.com");
    assert!(sent[0].subject.contains("invited you to Acme"), "{}", sent[0].subject);
    let link = cy.body["link"].as_str().unwrap();
    assert!(link.starts_with("https://scormcraft.example.com/invite#"), "{link}");
    assert!(sent[0].text.contains("as a reviewer") && sent[0].text.contains(link), "{}", sent[0].text);
    assert!(sent[1].subject.contains("invited you to Acme"), "{}", sent[1].subject);
    // Changing a member's role doesn't email again.
    c.json("POST", &members, Some(&owner), json!({ "email": "bob@example.com", "role": "admin" })).await;
    assert!(outbox.take().is_empty());

    let list = c.get(&members, &owner).await;
    assert_eq!(list.status, StatusCode::OK, "{:?}", list.body);
    let names: Vec<_> = list.body["members"].as_array().unwrap().iter().map(|m| (m["email"].clone(), m["role"].clone())).collect();
    assert_eq!(names, [(json!("ada@example.com"), json!("owner")), (json!("bob@example.com"), json!("admin"))]);
    assert_eq!(list.body["invitations"][0]["email"], "cy@example.com");
    let bob_id = list.body["members"][1]["userId"].as_str().unwrap().to_owned();
    let ada_id = list.body["members"][0]["userId"].as_str().unwrap().to_owned();

    // An admin can't remove the owner above them; nobody can remove the last owner.
    let up = c.json("DELETE", &format!("{members}/{ada_id}"), Some(&bob), json!(null)).await;
    assert_eq!(up.status, StatusCode::FORBIDDEN);
    let last = c.json("DELETE", &format!("{members}/{ada_id}"), Some(&owner), json!(null)).await;
    assert_eq!(last.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(last.body["issues"][0]["path"], "/user");

    let cancel = c.json("POST", &format!("/api/v1/tenants/{t}/invitations/cancel"), Some(&owner), json!({ "email": "cy@example.com" })).await;
    assert_eq!(cancel.status, StatusCode::NO_CONTENT);
    let gone = c.json("DELETE", &format!("{members}/{bob_id}"), Some(&owner), json!(null)).await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
    let list = c.get(&members, &owner).await;
    assert_eq!(list.body["members"].as_array().unwrap().len(), 1);
    assert!(list.body["invitations"].as_array().unwrap().is_empty());
    // Bob, no longer a member, can't see the list.
    assert_eq!(c.get(&members, &bob).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn assets_say_which_courses_use_them_and_a_used_one_cannot_be_deleted() {
    let c = Client::new().await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let upload = |name: &str| authed("POST", &format!("/api/v1/tenants/{t}/assets?name={name}"), &token, Some("image/png"), PNG);
    let used = c.send(upload("used.png")).await;
    let spare = c.send(upload("spare.png")).await;
    let (used_id, spare_id) = (used.body["id"].as_str().unwrap(), spare.body["id"].as_str().unwrap());

    let mut with_picture = course();
    with_picture["scenes"][0]["slides"][0]["blocks"] = json!([{
        "id": id(4), "type": "image", "src": used.body["path"], "alt": { "en": "A picture" },
        "position": { "x": 0, "y": 0 }, "size": { "width": 100, "height": 100 }
    }]);
    let created = c.json("POST", &format!("/api/v1/tenants/{t}/courses"), Some(&token), with_picture).await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);

    let usage = c.get(&format!("/api/v1/tenants/{t}/assets/usage"), &token).await;
    assert_eq!(usage.status, StatusCode::OK, "{:?}", usage.body);
    assert_eq!(usage.body, json!([{ "assetId": used_id, "courses": [{ "id": id(1), "title": "Safety 101" }], "themes": [] }]));

    let refused = c.send(authed("DELETE", &format!("/api/v1/tenants/{t}/assets/{used_id}"), &token, None, "")).await;
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(refused.body["error"], "in_use");
    assert!(refused.body["message"].as_str().unwrap().contains("Safety 101"));

    let deleted = c.send(authed("DELETE", &format!("/api/v1/tenants/{t}/assets/{spare_id}"), &token, None, "")).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_theme_packs_files_are_in_use_by_the_theme() {
    let c = client_with_builtin("1.0.0").await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    // Listing themes installs the pack and uploads its files.
    let themes = c.get(&format!("/api/v1/tenants/{t}/themes"), &token).await;
    let name = themes.body["items"][0]["pack"]["name"].as_str().unwrap().to_owned();
    let usage = c.get(&format!("/api/v1/tenants/{t}/assets/usage"), &token).await;
    let used = usage.body.as_array().unwrap();
    assert_eq!(used.len(), 2, "both of the pack's files: {usage:?}", usage = usage.body);
    assert!(used.iter().all(|u| u["themes"] == json!([name]) && u["courses"] == json!([])));
    let asset = used[0]["assetId"].as_str().unwrap();
    let refused = c.send(authed("DELETE", &format!("/api/v1/tenants/{t}/assets/{asset}"), &token, None, "")).await;
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert!(refused.body["message"].as_str().unwrap().contains(&format!("the theme “{name}”")));
}

/// A body that is not a zip is a course file, so it is held to the course
/// size limit before anything parses it.
#[tokio::test]
async fn an_oversized_non_zip_import_is_refused_before_parsing() {
    let c = Client::with(Config { max_json_bytes: 2_048, ..Config::default() }).await;
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let big = format!("[{}0]", "1,".repeat(4_000));
    let r = import(&c, &token, &t, big).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE, "{:?}", r.body);
    assert!(r.body.to_string().contains("at most"), "{:?}", r.body);
}

/// A package that takes a long time to convert must not stop the server
/// answering other requests, even with a single async worker thread.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_slow_import_does_not_stall_other_requests() {
    use std::io::Write;
    let c = Arc::new(Client::new().await);
    let (token, t) = c.signup("ada@example.com", "Acme").await;
    let manifest = r#"<?xml version="1.0"?><manifest xmlns="http://www.imsproject.org/xsd/imscp_rootv1p1p2" xmlns:adlcp="http://www.adlnet.org/xsd/adlcp_rootv1p2">
<organizations default="o"><organization identifier="o"><title>T</title><item identifier="i1" identifierref="r1"><title>x</title></item></organization></organizations>
<resources><resource identifier="r1" type="webcontent" adlcp:scormtype="sco" href="index.html"><file href="index.html"/></resource></resources></manifest>"#;
    let refs: String = (0..200_000).map(|i| format!("<img src=\"missing/{i}.png\">")).collect();
    let page = format!("<html><body><p>Hello</p>{refs}</body></html>");
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    for (name, bytes) in [("imsmanifest.xml", manifest.as_bytes()), ("index.html", page.as_bytes())] {
        zip.start_file(name, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    let body = out.into_inner();

    let c2 = c.clone();
    let import_task = tokio::spawn(async move { import(&c2, &token, &t, body).await.status });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let health = tokio::time::timeout(Duration::from_secs(5), c.send(Request::get("/healthz").body(Body::empty()).unwrap())).await.expect("healthz answered while the import ran");
    assert_eq!(health.status, StatusCode::OK);
    assert!(!import_task.is_finished(), "the import should still have been running, so the health check was not queued behind it");
    let _ = import_task.await;
}
