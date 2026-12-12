//! The Classic skin's ribbon, as data: the tabs, their groups and every
//! command a button runs. Nothing here draws anything; `office.rs` draws it
//! and runs the commands. Keeping the map as plain values is what lets tests
//! check that every command has a button, that every button names a command,
//! and how the keyboard moves between tabs.

use scormcraft_core::schema::{ContainerLayout, ShapeKind};

use crate::editor::actions::Layout;
use crate::i18n::mark;
use crate::editor::ribbon::home::SHAPES;

/// Pages the Help tab links to (the site and the issue tracker).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpPage {
    Docs,
    WhatsNew,
    ReportProblem,
}

impl HelpPage {
    #[cfg(test)]
    pub const ALL: [HelpPage; 3] = [HelpPage::Docs, HelpPage::WhatsNew, HelpPage::ReportProblem];

    pub fn url(self) -> &'static str {
        match self {
            HelpPage::Docs => "https://tryscormcraft.com/docs/",
            HelpPage::WhatsNew => "https://tryscormcraft.com/whats-new/",
            HelpPage::ReportProblem => "https://github.com/jasonsutter87/scormcraft/issues",
        }
    }
}

/// Everything a ribbon button, menu item or the quick-access bar can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    // Quick access
    Save,
    Undo,
    Redo,
    // Clipboard
    Paste,
    Cut,
    Copy,
    Duplicate,
    DeleteSelected,
    // Slides and scenes
    NewSlide(Layout),
    NewScene,
    DuplicateSlide,
    DeleteSlide,
    SlideProperties,
    ChangeDesign,
    MakeMaster,
    Variables,
    Voiceover,
    // Insert
    InsertText,
    InsertShape(ShapeKind),
    InsertButton,
    InsertHotspot,
    InsertSlider,
    InsertDial,
    InsertMarker,
    InsertEmbed,
    InsertContainer(ContainerLayout),
    WrapSelection(ContainerLayout),
    QuestionPool,
    // Publish
    Preview,
    Present,
    Export,
    // Views and panels
    NormalView,
    StoryView,
    PhoneView(bool),
    ToggleNotes,
    ToggleTimeline,
    ToggleLayers,
    ToggleProperties,
    ToggleTriggers,
    ToggleAnimations,
    ToggleReview,
    ToggleSnapGuides,
    ToggleGrid,
    ToggleGridSnap,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    Appearance,
    Help(HelpPage),
    /// Help > About SCORMCraft (a dialog, not a link).
    About,
}

/// Quiz layouts the Question menu offers.
pub const QUESTION_LAYOUTS: [Layout; 7] = [Layout::MultipleChoice, Layout::TrueFalse, Layout::Matching, Layout::FillInBlank, Layout::Numeric, Layout::Sequence, Layout::DragDrop];
const CONTAINERS: [ContainerLayout; 3] = [ContainerLayout::Row, ContainerLayout::Column, ContainerLayout::Grid];
#[cfg(test)]
const WRAPS: [ContainerLayout; 2] = [ContainerLayout::Row, ContainerLayout::Column];

impl Cmd {
    #[cfg(test)]
    /// Every command there is, once each. The tests hold the ribbon to
    /// exactly this list.
    pub fn every() -> Vec<Cmd> {
        let mut all = vec![
            Cmd::Save,
            Cmd::Undo,
            Cmd::Redo,
            Cmd::Paste,
            Cmd::Cut,
            Cmd::Copy,
            Cmd::Duplicate,
            Cmd::DeleteSelected,
            Cmd::NewScene,
            Cmd::DuplicateSlide,
            Cmd::DeleteSlide,
            Cmd::SlideProperties,
            Cmd::ChangeDesign,
            Cmd::MakeMaster,
            Cmd::Variables,
            Cmd::Voiceover,
            Cmd::InsertText,
            Cmd::InsertButton,
            Cmd::InsertHotspot,
            Cmd::InsertSlider,
            Cmd::InsertDial,
            Cmd::InsertMarker,
            Cmd::InsertEmbed,
            Cmd::QuestionPool,
            Cmd::Preview,
            Cmd::Present,
            Cmd::Export,
            Cmd::NormalView,
            Cmd::StoryView,
            Cmd::PhoneView(false),
            Cmd::PhoneView(true),
            Cmd::ToggleNotes,
            Cmd::ToggleTimeline,
            Cmd::ToggleLayers,
            Cmd::ToggleProperties,
            Cmd::ToggleTriggers,
            Cmd::ToggleAnimations,
            Cmd::ToggleReview,
            Cmd::ToggleSnapGuides,
            Cmd::ToggleGrid,
            Cmd::ToggleGridSnap,
            Cmd::ZoomIn,
            Cmd::ZoomOut,
            Cmd::ZoomFit,
            Cmd::Appearance,
        ];
        all.extend(Layout::ALL.iter().map(|&l| Cmd::NewSlide(l)));
        all.extend(SHAPES.iter().map(|&(k, _, _)| Cmd::InsertShape(k)));
        all.extend(CONTAINERS.iter().map(|&c| Cmd::InsertContainer(c)));
        all.extend(WRAPS.iter().map(|&c| Cmd::WrapSelection(c)));
        all.extend(HelpPage::ALL.iter().map(|&p| Cmd::Help(p)));
        all.push(Cmd::About);
        all
    }
}

/// A button: the command it runs, its visible label, its description (the
/// tooltip and the screen reader name) and its line icon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Btn {
    pub cmd: Cmd,
    pub label: &'static str,
    pub tip: &'static str,
    pub icon: &'static str,
}

const fn btn(cmd: Cmd, label: &'static str, tip: &'static str, icon: &'static str) -> Btn {
    Btn { cmd, label, tip, icon }
}

/// Menus that open from an arrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    NewSlide,
    Shapes,
    Interactive,
    Containers,
    Question,
}

/// One row of a menu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Entry {
    Cmd { cmd: Cmd, label: &'static str, icon: &'static str },
    Title(&'static str),
    Rule,
    /// The pack templates, offered when the course uses a theme pack.
    Templates,
}

fn item(cmd: Cmd, label: &'static str, icon: &'static str) -> Entry {
    Entry::Cmd { cmd, label, icon }
}

impl Menu {
    pub fn entries(self) -> Vec<Entry> {
        match self {
            Menu::NewSlide => {
                let mut v = vec![Entry::Title(mark("Layouts"))];
                v.extend(Layout::ALL.iter().map(|&l| item(Cmd::NewSlide(l), l.label(), l.icon())));
                v.push(Entry::Templates);
                v
            }
            Menu::Shapes => SHAPES.iter().map(|&(k, icon, label)| item(Cmd::InsertShape(k), label, icon)).collect(),
            Menu::Interactive => vec![
                item(Cmd::InsertSlider, mark("Slider"), "add"),
                item(Cmd::InsertDial, mark("Dial"), "circle"),
                item(Cmd::InsertMarker, mark("Info marker"), "question"),
                item(Cmd::InsertEmbed, mark("Embed"), "media"),
            ],
            Menu::Containers => {
                let icon = |c: ContainerLayout| match c {
                    ContainerLayout::Column => "layout-column",
                    ContainerLayout::Grid => "layout-grid",
                    _ => "layout-row",
                };
                let name = |c: ContainerLayout| match c {
                    ContainerLayout::Column => mark("Column"),
                    ContainerLayout::Grid => mark("Grid"),
                    _ => mark("Row"),
                };
                let mut v: Vec<Entry> = CONTAINERS.iter().map(|&c| item(Cmd::InsertContainer(c), name(c), icon(c))).collect();
                v.push(Entry::Rule);
                v.push(item(Cmd::WrapSelection(ContainerLayout::Row), mark("Wrap selection in row"), "layout-row"));
                v.push(item(Cmd::WrapSelection(ContainerLayout::Column), mark("Wrap selection in column"), "layout-column"));
                v
            }
            Menu::Question => {
                let mut v: Vec<Entry> = QUESTION_LAYOUTS.iter().map(|&l| item(Cmd::NewSlide(l), l.label(), l.icon())).collect();
                v.push(Entry::Rule);
                v.push(item(Cmd::QuestionPool, mark("Question pool from slides…"), "scene"));
                v
            }
        }
    }

    /// The commands the menu offers.
    #[cfg(test)]
    pub fn cmds(self) -> Vec<Cmd> {
        self.entries().into_iter().filter_map(|e| if let Entry::Cmd { cmd, .. } = e { Some(cmd) } else { None }).collect()
    }
}

/// Controls that are not a single command: boxes, pickers and menus that
/// already exist as components and are placed in a group as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Widget {
    /// Font, size, bold, italic, underline, colour, alignment.
    TextFormat,
    /// Fill and outline colour of the selection.
    ShapeColours,
    /// Arrange, align and flip menus.
    ArrangeTools,
    /// Pick a picture file and insert it.
    PicturePicker,
    /// Pick a video or audio file and insert it.
    MediaPicker,
    /// The course's reusable components, once there are any.
    Components,
    /// Guides and grid settings.
    GridMenu,
    /// The Review button with its comment count.
    Review,
    /// Check for updates (the Mac app only).
    Updates,
}

/// One control in a group.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Item {
    /// A large button: 32px icon over the label.
    Big(Btn),
    /// A large button whose lower half opens a menu; the upper half runs its command.
    BigSplit(Btn, Menu),
    /// A large button that only opens a menu.
    BigMenu { label: &'static str, tip: &'static str, icon: &'static str, menu: Menu },
    /// A column of small buttons (icon and label on one line).
    Stack(&'static [Btn]),
    Widget(Widget),
}

#[derive(Debug, Clone, Copy)]
pub struct Group {
    pub name: &'static str,
    pub items: &'static [Item],
}

/// What a tab shows. Design, Transitions and Format are existing groups of
/// controls (themes, timing, size and position) that are placed as they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    Groups(&'static [Group]),
    Design,
    Transitions,
    Format,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TabId {
    Home,
    Insert,
    Slides,
    Format,
    Design,
    Transitions,
    Animations,
    View,
    Help,
}

impl PartialEq for Group {
    fn eq(&self, o: &Self) -> bool {
        self.name == o.name
    }
}
impl Eq for Group {}

#[derive(Debug, Clone, Copy)]
pub struct Tab {
    pub id: TabId,
    pub label: &'static str,
    pub content: Content,
}

impl TabId {
    pub fn tab(self) -> &'static Tab {
        TABS.iter().find(|t| t.id == self).expect("every tab is in TABS")
    }
}

use Cmd::*;
use Item::*;

const HOME: &[Group] = &[
    Group {
        name: mark("Clipboard"),
        items: &[
            Big(btn(Paste, mark("Paste"), mark("Paste (⌘V)"), "paste")),
            Stack(&[btn(Cut, mark("Cut"), mark("Cut (⌘X)"), "cut"), btn(Copy, mark("Copy"), mark("Copy (⌘C)"), "copy"), btn(Duplicate, mark("Duplicate"), mark("Duplicate (⌘D)"), "duplicate")]),
        ],
    },
    Group {
        name: mark("Slide"),
        items: &[
            BigSplit(btn(NewSlide(Layout::TitleAndContent), mark("New Slide"), mark("New slide (Title and Content)"), "add"), Menu::NewSlide),
            Stack(&[
                btn(DuplicateSlide, mark("Duplicate Slide"), mark("Duplicate slide"), "duplicate"),
                btn(DeleteSlide, mark("Delete Slide"), mark("Delete slide"), "delete"),
                btn(SlideProperties, mark("Slide Properties"), mark("Slide properties"), "settings"),
            ]),
        ],
    },
    Group { name: mark("Font"), items: &[Widget(self::Widget::TextFormat)] },
    Group { name: mark("Drawing"), items: &[Widget(self::Widget::ShapeColours), Widget(self::Widget::ArrangeTools), Stack(&[btn(DeleteSelected, mark("Delete"), mark("Delete (Del)"), "delete")])] },
    Group {
        name: mark("Publish"),
        items: &[
            Big(btn(Preview, mark("Preview"), mark("Preview from this slide (⇧F5)"), "play-here")),
            Big(btn(Present, mark("Present"), mark("Present from the beginning (F5)"), "play")),
            Stack(&[btn(Export, mark("Export"), mark("Export the course as a package or a website"), "download")]),
            Widget(self::Widget::Review),
        ],
    },
];

const INSERT: &[Group] = &[
    Group {
        name: mark("Slides"),
        items: &[
            BigSplit(btn(NewSlide(Layout::TitleAndContent), mark("New Slide"), mark("New slide (Title and Content)"), "add"), Menu::NewSlide),
            Stack(&[btn(NewScene, mark("New Scene"), mark("New scene"), "scene")]),
        ],
    },
    Group { name: mark("Text"), items: &[Big(btn(InsertText, mark("Text Box"), mark("Add a text box"), "text"))] },
    Group {
        name: mark("Shapes"),
        items: &[
            BigMenu { label: mark("Shape"), tip: mark("Add a shape"), icon: "shapes", menu: Menu::Shapes },
            Big(btn(InsertButton, mark("Button"), mark("Add a button"), "button")),
            Big(btn(InsertHotspot, mark("Hotspot"), mark("Add a hotspot: a clickable area for triggers"), "hotspot")),
            BigMenu { label: mark("Layout Box"), tip: mark("Layout box: add a row, column or grid, or wrap the selection in one"), icon: "layout-row", menu: Menu::Containers },
        ],
    },
    Group {
        name: mark("Media"),
        items: &[Widget(self::Widget::PicturePicker), Widget(self::Widget::MediaPicker), Big(btn(Voiceover, mark("Voiceover"), mark("Voiceover: narration and subtitles for this slide"), "mic"))],
    },
    Group {
        name: mark("Interactions"),
        items: &[
            BigMenu { label: mark("Interactive"), tip: mark("Interactive: add a slider, dial, info marker or embed"), icon: "add", menu: Menu::Interactive },
            BigMenu { label: mark("Question"), tip: mark("Add a question slide"), icon: "question", menu: Menu::Question },
            Widget(self::Widget::Components),
        ],
    },
];

const SLIDES: &[Group] = &[
    Group {
        name: mark("Scenes"),
        items: &[Big(btn(NewScene, mark("New Scene"), mark("New scene"), "scene")), Big(btn(StoryView, mark("Story View"), mark("Story View: every scene and where it leads"), "story"))],
    },
    Group {
        name: mark("Slide"),
        items: &[
            BigSplit(btn(NewSlide(Layout::TitleAndContent), mark("New Slide"), mark("New slide (Title and Content)"), "add"), Menu::NewSlide),
            Stack(&[
                btn(DuplicateSlide, mark("Duplicate Slide"), mark("Duplicate slide"), "duplicate"),
                btn(DeleteSlide, mark("Delete Slide"), mark("Delete slide"), "delete"),
                btn(SlideProperties, mark("Slide Properties"), mark("Slide properties"), "settings"),
            ]),
        ],
    },
    Group {
        name: mark("Layout"),
        items: &[
            Big(btn(ChangeDesign, mark("Change Design"), mark("Change design: this slide's content in other layouts"), "layout")),
            Big(btn(MakeMaster, mark("Slide Master"), mark("Slide master: make one from this slide"), "slide")),
        ],
    },
    Group { name: mark("Course"), items: &[Big(btn(Variables, mark("Variables"), mark("Variables: create and manage the course's variables"), "variable"))] },
];

const ANIMATIONS: &[Group] = &[
    Group {
        name: mark("Animation"),
        items: &[
            Big(btn(ToggleAnimations, mark("Animation Pane"), mark("Animation pane: effects, timing and motion paths"), "animation")),
            Big(btn(ToggleTimeline, mark("Timeline"), mark("Timeline"), "timeline")),
        ],
    },
    Group { name: mark("Narration"), items: &[Big(btn(Voiceover, mark("Voiceover"), mark("Voiceover: narration and subtitles for this slide"), "mic"))] },
    Group { name: mark("Preview"), items: &[Big(btn(Preview, mark("Preview Slide"), mark("Preview slide from here (⇧F5)"), "play-here"))] },
];

const VIEW: &[Group] = &[
    Group {
        name: mark("Course Views"),
        items: &[
            Big(btn(NormalView, mark("Normal"), mark("Normal view: back to editing slides"), "slide")),
            Big(btn(StoryView, mark("Story View"), mark("Story View: every scene and where it leads"), "story")),
        ],
    },
    Group {
        name: mark("Show"),
        items: &[
            Stack(&[
                btn(ToggleNotes, mark("Notes"), mark("Notes: show the notes under the slide"), "notes"),
                btn(ToggleTimeline, mark("Timeline"), mark("Timeline"), "timeline"),
                btn(ToggleLayers, mark("Layers"), mark("Layers"), "layers"),
            ]),
            Stack(&[
                btn(ToggleProperties, mark("Properties"), mark("Properties: show the properties section of the side panel"), "format-pane"),
                btn(ToggleTriggers, mark("Triggers"), mark("Triggers: make the slide react (⌘⇧T)"), "trigger"),
                btn(ToggleReview, mark("Review"), mark("Review: comments and review links"), "comment"),
            ]),
        ],
    },
    Group {
        name: mark("Slide Preview"),
        items: &[Big(btn(PhoneView(false), mark("Desktop"), mark("Desktop"), "desktop")), Big(btn(PhoneView(true), mark("Phone"), mark("Phone, held upright"), "phone"))],
    },
    Group {
        name: mark("Zoom"),
        items: &[
            Big(btn(ZoomFit, mark("Fit to Window"), mark("Fit to window: fit the slide to the window"), "fit")),
            Stack(&[btn(ZoomIn, mark("Zoom In"), mark("Zoom in"), "zoom"), btn(ZoomOut, mark("Zoom Out"), mark("Zoom out"), "zoom-out")]),
        ],
    },
    Group {
        name: mark("Guides"),
        items: &[Stack(&[btn(ToggleSnapGuides, mark("Smart Guides"), mark("Smart guides: snap to other blocks and the slide while dragging"), "select"), btn(ToggleGrid, mark("Grid"), mark("Grid: show it on the slide"), "grid"), btn(ToggleGridSnap, mark("Snap to Grid"), mark("Snap to grid: snap drags to it"), "grid")]), Widget(self::Widget::GridMenu)],
    },
    Group { name: mark("Window"), items: &[Big(btn(Appearance, mark("Appearance"), mark("Appearance: skins change colours, corners, font and where the toolbar lives"), "settings"))] },
];

const HELP: &[Group] = &[
    Group {
        name: mark("Help"),
        items: &[
            Big(btn(Help(HelpPage::Docs), mark("Help Center"), mark("Help center: guides and how-tos on the website"), "info")),
            Big(btn(Help(HelpPage::WhatsNew), mark("What's New"), mark("What's new: what changed in each release"), "sparkle")),
            Big(btn(Help(HelpPage::ReportProblem), mark("Report a Problem"), mark("Report a problem or ask for something on GitHub"), "flag")),
            Big(btn(About, mark("About SCORMCraft"), mark("About SCORMCraft: version, links and the people to thank"), "info")),
        ],
    },
    Group { name: mark("Updates"), items: &[Widget(self::Widget::Updates)] },
];

/// Every tab, in the order the strip shows them. Format only appears while
/// something is selected.
pub const TABS: [Tab; 9] = [
    Tab { id: TabId::Home, label: mark("Home"), content: Content::Groups(HOME) },
    Tab { id: TabId::Insert, label: mark("Insert"), content: Content::Groups(INSERT) },
    Tab { id: TabId::Slides, label: mark("Slides"), content: Content::Groups(SLIDES) },
    Tab { id: TabId::Format, label: mark("Format"), content: Content::Format },
    Tab { id: TabId::Design, label: mark("Design"), content: Content::Design },
    Tab { id: TabId::Transitions, label: mark("Transitions"), content: Content::Transitions },
    Tab { id: TabId::Animations, label: mark("Animations"), content: Content::Groups(ANIMATIONS) },
    Tab { id: TabId::View, label: mark("View"), content: Content::Groups(VIEW) },
    Tab { id: TabId::Help, label: mark("Help"), content: Content::Groups(HELP) },
];

/// The tabs on show: all of them, with Format only when something is selected.
pub fn visible_tabs(has_selection: bool) -> Vec<TabId> {
    TABS.iter().map(|t| t.id).filter(|&id| id != TabId::Format || has_selection).collect()
}

/// Where an arrow, Home or End key takes focus from `current`, wrapping at
/// the ends. `None` for any other key.
pub fn tab_after(tabs: &[TabId], current: TabId, key: &str) -> Option<TabId> {
    let at = tabs.iter().position(|&t| t == current).unwrap_or(0);
    let n = tabs.len();
    if n == 0 {
        return None;
    }
    let to = match key {
        "ArrowRight" => (at + 1) % n,
        "ArrowLeft" => (at + n - 1) % n,
        "Home" => 0,
        "End" => n - 1,
        _ => return None,
    };
    Some(tabs[to])
}

/// The tab to show: the chosen one, or Home when it has gone (Format after
/// the selection is cleared).
pub fn effective_tab(chosen: TabId, has_selection: bool) -> TabId {
    if visible_tabs(has_selection).contains(&chosen) { chosen } else { TabId::Home }
}

#[cfg(test)]
fn item_cmds(i: &Item, out: &mut Vec<Cmd>) {
    match i {
        Big(b) => out.push(b.cmd),
        BigSplit(b, m) => {
            out.push(b.cmd);
            out.extend(m.cmds());
        }
        BigMenu { menu, .. } => out.extend(menu.cmds()),
        Stack(bs) => out.extend(bs.iter().map(|b| b.cmd)),
        Widget(_) => {}
    }
}

#[cfg(test)]
/// Every command with a button anywhere on the ribbon, plus the quick-access
/// bar's three (which sit in the title bar, not on a tab).
pub fn ribbon_cmds() -> Vec<Cmd> {
    let mut out = vec![Save, Undo, Redo];
    for t in TABS.iter() {
        if let Content::Groups(gs) = t.content {
            for g in gs {
                for i in g.items {
                    item_cmds(i, &mut out);
                }
            }
        }
    }
    out
}

/// What the editor is showing, as far as the buttons care: which can be used
/// and which are switched on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct State {
    pub selected: bool,
    pub can_paste: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub notes: bool,
    pub timeline: bool,
    pub layers: bool,
    pub properties: bool,
    pub triggers: bool,
    pub animations: bool,
    pub review: bool,
    pub story: bool,
    pub phone: bool,
    pub snap_guides: bool,
    pub grid: bool,
    pub grid_snap: bool,
    pub fit: bool,
}

impl Cmd {
    /// Whether the command can be used right now.
    pub fn enabled(self, s: &State) -> bool {
        match self {
            Cmd::Paste => s.can_paste,
            Cmd::Cut | Cmd::Copy | Cmd::Duplicate | Cmd::DeleteSelected => s.selected,
            Cmd::Undo => s.can_undo,
            Cmd::Redo => s.can_redo,
            _ => true,
        }
    }

    /// For a switch, whether it is on; `None` for a command that isn't one.
    pub fn pressed(self, s: &State) -> Option<bool> {
        Some(match self {
            Cmd::ToggleNotes => s.notes,
            Cmd::ToggleTimeline => s.timeline,
            Cmd::ToggleLayers => s.layers,
            Cmd::ToggleProperties => s.properties,
            Cmd::ToggleTriggers => s.triggers,
            Cmd::ToggleAnimations => s.animations,
            Cmd::ToggleReview => s.review,
            Cmd::ToggleSnapGuides => s.snap_guides,
            Cmd::ToggleGrid => s.grid,
            Cmd::ToggleGridSnap => s.grid_snap,
            Cmd::StoryView => s.story,
            Cmd::NormalView => !s.story,
            Cmd::PhoneView(p) => s.phone == p,
            Cmd::ZoomFit => s.fit,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dedup(mut v: Vec<Cmd>) -> Vec<Cmd> {
        let mut out: Vec<Cmd> = Vec::new();
        for c in v.drain(..) {
            if !out.contains(&c) {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn every_command_has_a_button() {
        let on_ribbon = dedup(ribbon_cmds());
        let missing: Vec<_> = Cmd::every().into_iter().filter(|c| !on_ribbon.contains(c)).collect();
        assert!(missing.is_empty(), "commands with no ribbon button: {missing:?}");
    }

    #[test]
    fn every_button_runs_a_known_command() {
        let known = Cmd::every();
        let orphans: Vec<_> = ribbon_cmds().into_iter().filter(|c| !known.contains(c)).collect();
        assert!(orphans.is_empty(), "buttons for commands that aren't listed: {orphans:?}");
        let unique = dedup(known.clone());
        assert_eq!(unique.len(), known.len(), "a command is listed twice in Cmd::every");
    }

    #[test]
    fn every_tab_and_group_has_something_in_it() {
        for t in TABS.iter() {
            assert!(!t.label.is_empty());
            if let Content::Groups(gs) = t.content {
                assert!(!gs.is_empty(), "{} is empty", t.label);
                for g in gs {
                    assert!(!g.name.is_empty() && !g.items.is_empty(), "{}: group {:?} is empty", t.label, g.name);
                }
            }
        }
        let mut ids: Vec<_> = TABS.iter().map(|t| t.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), TABS.len());
    }

    #[test]
    fn buttons_have_labels_tips_and_icons() {
        for t in TABS.iter() {
            let Content::Groups(gs) = t.content else { continue };
            for g in gs {
                for i in g.items {
                    let bs: Vec<Btn> = match i {
                        Big(b) | BigSplit(b, _) => vec![*b],
                        Stack(bs) => bs.to_vec(),
                        BigMenu { label, tip, icon, .. } => vec![btn(Cmd::Save, label, tip, icon)],
                        Widget(_) => vec![],
                    };
                    for b in bs {
                        assert!(!b.label.is_empty() && !b.tip.is_empty() && !b.icon.is_empty(), "{b:?}");
                    }
                }
            }
        }
        for m in [Menu::NewSlide, Menu::Shapes, Menu::Interactive, Menu::Containers, Menu::Question] {
            for e in m.entries() {
                if let Entry::Cmd { label, icon, .. } = e {
                    assert!(!label.is_empty() && !icon.is_empty());
                }
            }
        }
    }

    #[test]
    fn switches_report_their_state_and_commands_do_not() {
        let on = State { notes: true, story: true, phone: true, ..State::default() };
        assert_eq!(Cmd::ToggleNotes.pressed(&on), Some(true));
        assert_eq!(Cmd::ToggleTimeline.pressed(&on), Some(false));
        assert_eq!(Cmd::PhoneView(true).pressed(&on), Some(true));
        assert_eq!(Cmd::PhoneView(false).pressed(&on), Some(false));
        assert_eq!(Cmd::NormalView.pressed(&on), Some(false));
        assert_eq!(Cmd::Paste.pressed(&on), None);
        assert!(!Cmd::Cut.enabled(&State::default()));
        assert!(Cmd::Cut.enabled(&State { selected: true, ..State::default() }));
        assert!(!Cmd::Paste.enabled(&State::default()));
        assert!(Cmd::NewScene.enabled(&State::default()));
    }

    #[test]
    fn help_links_are_https() {
        for p in HelpPage::ALL {
            assert!(p.url().starts_with("https://"), "{p:?}");
        }
    }

    #[test]
    fn format_tab_needs_a_selection() {
        assert!(!visible_tabs(false).contains(&TabId::Format));
        assert!(visible_tabs(true).contains(&TabId::Format));
        assert_eq!(effective_tab(TabId::Format, false), TabId::Home);
        assert_eq!(effective_tab(TabId::Format, true), TabId::Format);
        assert_eq!(effective_tab(TabId::View, false), TabId::View);
    }

    #[test]
    fn arrows_move_between_tabs_and_wrap() {
        let tabs = visible_tabs(false);
        assert_eq!(tab_after(&tabs, TabId::Home, "ArrowRight"), Some(TabId::Insert));
        assert_eq!(tab_after(&tabs, TabId::Home, "ArrowLeft"), Some(TabId::Help));
        assert_eq!(tab_after(&tabs, TabId::Help, "ArrowRight"), Some(TabId::Home));
        assert_eq!(tab_after(&tabs, TabId::View, "Home"), Some(TabId::Home));
        assert_eq!(tab_after(&tabs, TabId::Home, "End"), Some(TabId::Help));
        assert_eq!(tab_after(&tabs, TabId::Home, "a"), None);
        assert_eq!(tab_after(&[], TabId::Home, "ArrowRight"), None);
        // With a selection the contextual tab sits between Slides and Design.
        let with = visible_tabs(true);
        assert_eq!(tab_after(&with, TabId::Slides, "ArrowRight"), Some(TabId::Format));
        assert_eq!(tab_after(&with, TabId::Format, "ArrowRight"), Some(TabId::Design));
    }
}
