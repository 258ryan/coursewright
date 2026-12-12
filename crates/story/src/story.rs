//! `story/story.xml`: variables, the media library, scenes and quiz settings.

use std::collections::HashMap;

use roxmltree::Node;

use crate::archive::{resolve_target, Package, STORY_PATH};
use crate::error::ImportError;
use crate::xml::{self, attr, child, children, descendants, num};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarType {
    Number,
    Text,
    Bool,
}

/// A variable the author made (Storyline's own `Player.*` and `Quiz1.*` are
/// not kept: they have no value to import).
#[derive(Debug, Clone)]
pub struct StoryVar {
    pub guid: String,
    pub name: String,
    pub kind: VarType,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Audio,
    Video,
    Captions,
    Other,
}

/// The script and voice an AI narration was generated from.
#[derive(Debug, Clone)]
pub struct Tts {
    pub text: String,
    pub voice_id: Option<String>,
}

/// One entry of the media library.
#[derive(Debug, Clone)]
pub struct MediaItem {
    pub guid: String,
    pub kind: MediaKind,
    /// The `type` attribute: `Png`, `Mp3`, `Vtt` ...
    pub type_name: String,
    pub display_name: String,
    /// Size of the file, which is how it is found in the zip.
    pub bytes: Option<u64>,
    /// File name (no extension) the authoring tool wrote it under, when the
    /// library says: the zip prefixes it with `R`.
    pub file_hint: Option<String>,
    pub tts: Option<Tts>,
}

#[derive(Debug, Clone)]
pub struct SceneRef {
    pub guid: String,
    pub name: String,
    /// Package paths of the scene's slides, in order.
    pub slides: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Story {
    pub vars: Vec<StoryVar>,
    pub media: Vec<MediaItem>,
    pub scenes: Vec<SceneRef>,
    /// Slide size, in Storyline's pixels.
    pub stage: Option<(f64, f64)>,
    /// `en-US` and the like, from the default voice.
    pub locale: Option<String>,
    pub default_voice: Option<String>,
    /// Pass mark of the first quiz, 0..=100.
    pub pass_score: Option<f64>,
    /// Slides sitting in question banks, which are not imported.
    pub bank_slides: usize,
}

impl Story {
    pub fn read(pkg: &Package) -> Result<Story, ImportError> {
        let bytes = pkg.get(STORY_PATH).ok_or(ImportError::NotStoryline)?;
        let text = xml::text(bytes);
        let doc = crate::xml::parse(&text).map_err(|e| ImportError::BadStory(e.to_string()))?;
        let root = doc.root_element();
        if root.tag_name().name() != "story" {
            return Err(ImportError::BadStory("the root element is not <story>".into()));
        }
        let rels = slide_targets(pkg);
        let mut story = Story {
            vars: child(root, "varLst").map(|l| children(l, "var").filter_map(var).collect()).unwrap_or_default(),
            media: child(root, "mediaLst").map(media_items).unwrap_or_default(),
            ..Story::default()
        };
        if let Some(list) = child(root, "sceneLst") {
            for scene in children(list, "scene") {
                let slides: Vec<String> = child(scene, "sldIdLst")
                    .map(|l| children(l, "sldId").filter_map(|s| rels.get(s.text()?.trim()).cloned()).collect())
                    .unwrap_or_default();
                story.scenes.push(SceneRef { guid: attr(scene, "g").unwrap_or_default().to_owned(), name: attr(scene, "name").unwrap_or_default().to_owned(), slides });
            }
        }
        story.stage = child(root, "propLst").and_then(|props| {
            let size = children(props, "prop").find(|p| p.attribute("id") == Some("15"))?;
            let sz = child(size, "sz")?;
            Some((num(sz, "w")?, num(sz, "h")?)).filter(|(w, h)| *w > 0.0 && *h > 0.0)
        });
        if let Some(v) = child(root, "defaultVoice") {
            story.locale = attr(v, "langCode").map(str::to_owned);
            story.default_voice = attr(v, "voiceName").or_else(|| attr(v, "id")).map(str::to_owned);
        }
        if let Some(quiz) = child(root, "quizMgr") {
            story.pass_score = descendants(quiz, "quiz").find_map(|q| num(q, "passScore")).filter(|p| (0.0..=100.0).contains(p));
            story.bank_slides = child(quiz, "bankLst").map_or(0, |b| descendants(b, "sldId").count());
        }
        Ok(story)
    }
}

/// Slide relationship id to the slide's package path.
fn slide_targets(pkg: &Package) -> HashMap<String, String> {
    let rels_path = "story/_rels/story.xml.rels";
    let Some(bytes) = pkg.get(rels_path) else { return HashMap::new() };
    let text = xml::text(bytes);
    let Ok(doc) = crate::xml::parse(&text) else { return HashMap::new() };
    descendants(doc.root_element(), "Relationship")
        .filter(|r| r.attribute("Type").is_some_and(|t| t.rsplit('/').next() == Some("slide")))
        .filter_map(|r| {
            let path = resolve_target(STORY_PATH, r.attribute("Target")?)?;
            pkg.get(&path)?;
            Some((r.attribute("Id")?.to_owned(), path))
        })
        .collect()
}

fn var(n: Node) -> Option<StoryVar> {
    // Besides the author's own, the score variables of a results slide
    // (`Results.ScorePoints`): the player keeps those up to date by name.
    let score = n.attribute("type") == Some("prop")
        && n.attribute("name").and_then(|v| v.split_once('.')).is_some_and(|(_, k)| matches!(k, "ScorePoints" | "ScorePercent" | "PassPoints" | "PassPercent"));
    if n.attribute("type") != Some("user") && !score {
        return None;
    }
    let kind = match n.attribute("dataType")? {
        "num" => VarType::Number,
        "text" => VarType::Text,
        "bool" => VarType::Bool,
        _ => return None,
    };
    Some(StoryVar {
        guid: attr(n, "g")?.to_owned(),
        name: attr(n, "name")?.to_owned(),
        kind,
        value: n.attribute("val").unwrap_or_default().to_owned(),
    })
}

fn media_items(list: Node) -> Vec<MediaItem> {
    list.descendants()
        .filter(|n| n.is_element() && n.has_attribute("g") && n.has_attribute("type"))
        .filter_map(|n| {
            let type_name = n.attribute("type")?.to_owned();
            let tts = child(n, "aiAudioTts").and_then(|t| {
                let text = t.attribute("text")?.replace("\r\n", "\n").replace('\r', "\n");
                (!text.trim().is_empty()).then(|| Tts { text, voice_id: attr(t, "voiceId").map(str::to_owned) })
            });
            let file_hint = child(n, "props").and_then(|p| attr(p, "file")).and_then(|f| {
                let name = f.rsplit(['\\', '/']).next()?;
                Some(name.rsplit_once('.').map_or(name, |(stem, _)| stem).to_owned())
            });
            Some(MediaItem {
                guid: attr(n, "g")?.to_owned(),
                kind: kind_of(&type_name),
                type_name,
                display_name: n.attribute("displayName").unwrap_or_default().to_owned(),
                bytes: num(n, "bytes").filter(|b| *b >= 0.0).map(|b| b as u64),
                file_hint,
                tts,
            })
        })
        .collect()
}

fn kind_of(type_name: &str) -> MediaKind {
    match type_name.to_ascii_lowercase().as_str() {
        "png" | "jpeg" | "jpg" | "gif" | "bmp" | "svg" | "webp" => MediaKind::Image,
        "mp3" | "wav" | "m4a" | "ogg" | "aac" | "audio" => MediaKind::Audio,
        "mp4" | "mov" | "webm" | "m4v" | "video" => MediaKind::Video,
        "vtt" | "srt" => MediaKind::Captions,
        _ => MediaKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::testing::zip_of;

    const STORY: &str = r#"<story>
      <varLst>
        <var g="v1" name="Player.ZoomToFit" dataType="bool" val="false" type="builtIn"/>
        <var g="v2" name="Score" dataType="num" val="3" type="user"/>
        <var g="v3" name="Name" dataType="text" val="Ann" type="user"/>
        <var g="v4" name="Done" dataType="bool" val="true" type="user"/>
        <var g="v5" name="Quiz1.ScorePoints" dataType="num" val="0" type="prop"/>
      </varLst>
      <mediaLst><mediaLst>
        <media g="m1" type="Png" displayName="a.png" bytes="12"/>
        <audio g="m2" type="Mp3" displayName="Hello" bytes="34">
          <aiAudioTts text="Hello&#13;&#10;there" voiceId="abc123"/>
          <props file="C:\Temp\Articulate\xyz789.wav"/>
        </audio>
        <media g="m3" type="Vtt" displayName="" bytes="5"/>
      </mediaLst></mediaLst>
      <sceneLst>
        <scene name="Intro"><sldIdLst><sldId>R1</sldId><sldId>R2</sldId></sldIdLst></scene>
        <scene name="End"><sldIdLst><sldId>R3</sldId><sldId>RGONE</sldId></sldIdLst></scene>
      </sceneLst>
      <propLst><prop id="15"><sz w="960" h="540"/></prop></propLst>
      <defaultVoice id="Joanna" langCode="en-US" voiceName="Joanna"/>
      <quizMgr><bankLst><scene><sldIdLst><sldId>X</sldId></sldIdLst></scene></bankLst>
        <quizLst><quiz passScore="60"/></quizLst></quizMgr>
    </story>"#;

    const RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
      <Relationship Type="slide" Target="/story/slides/slide.xml" Id="R1"/>
      <Relationship Type="slide" Target="/story/slides/slide2.xml" Id="R2"/>
      <Relationship Type="slide" Target="/story/slides/slide3.xml" Id="R3"/>
      <Relationship Type="slide" Target="/../escape.xml" Id="REVIL"/>
      <Relationship Type="media" Target="/story/media/a.png" Id="RM"/>
    </Relationships>"#;

    fn package() -> Package {
        let z = zip_of(&[
            (STORY_PATH, STORY.as_bytes()),
            ("story/_rels/story.xml.rels", RELS.as_bytes()),
            ("story/slides/slide.xml", b"<sld/>"),
            ("story/slides/slide2.xml", b"<sld/>"),
            ("story/slides/slide3.xml", b"<sld/>"),
        ]);
        Package::read(&z).unwrap()
    }

    #[test]
    fn reads_variables_scenes_media_and_settings() {
        let s = Story::read(&package()).unwrap();
        let vars: Vec<_> = s.vars.iter().map(|v| (v.name.as_str(), v.kind, v.value.as_str())).collect();
        assert_eq!(vars, [("Score", VarType::Number, "3"), ("Name", VarType::Text, "Ann"), ("Done", VarType::Bool, "true"), ("Quiz1.ScorePoints", VarType::Number, "0")]);
        assert_eq!(s.scenes.len(), 2);
        assert_eq!(s.scenes[0].name, "Intro");
        assert_eq!(s.scenes[0].slides, ["story/slides/slide.xml", "story/slides/slide2.xml"]);
        assert_eq!(s.scenes[1].slides, ["story/slides/slide3.xml"], "a slide that isn't in the file is dropped");
        assert_eq!(s.stage, Some((960.0, 540.0)));
        assert_eq!(s.locale.as_deref(), Some("en-US"));
        assert_eq!(s.pass_score, Some(60.0));
        assert_eq!(s.bank_slides, 1);
        assert_eq!(s.media.len(), 3);
        assert_eq!((s.media[0].kind, s.media[0].bytes), (MediaKind::Image, Some(12)));
        let tts = s.media[1].tts.as_ref().unwrap();
        assert_eq!((tts.text.as_str(), tts.voice_id.as_deref()), ("Hello\nthere", Some("abc123")));
        assert_eq!(s.media[1].file_hint.as_deref(), Some("xyz789"));
        assert_eq!(s.media[2].kind, MediaKind::Captions);
    }

    #[test]
    fn refuses_what_is_not_a_story() {
        let none = Package::read(&zip_of(&[("a.txt", b"x")])).unwrap();
        assert!(matches!(Story::read(&none), Err(ImportError::NotStoryline)));
        let bad = Package::read(&zip_of(&[(STORY_PATH, b"<nope/>")])).unwrap();
        assert!(matches!(Story::read(&bad), Err(ImportError::BadStory(_))));
        let broken = Package::read(&zip_of(&[(STORY_PATH, b"<story>")])).unwrap();
        assert!(matches!(Story::read(&broken), Err(ImportError::BadStory(_))));
    }
}
