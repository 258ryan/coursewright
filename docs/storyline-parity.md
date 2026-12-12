# Storyline parity checklist

Target: Articulate Storyline, Windows first. Baseline: SCORMCraft 0.2.1 source.

Status: **code** = found in the source, not yet tried; **missing** = not found;
**check** = needs a hands-on test. Nothing here is verified as working yet.
The Storyline side is from general knowledge, not a side-by-side comparison.

| Phase | Feature | Status |
|---|---|---|
| 1 | Multiple choice, multiple response | code |
| 1 | True/false, matching, fill in the blank, drag and drop | code |
| 1 | Sequence (drag and drop, drop-down), matching drop-down | missing |
| 1 | Numeric, word bank, hotspot question | missing |
| 1 | Survey questions (Likert, essay, short answer, ranking and others) | missing |
| 1 | Freeform pick one, pick many, text entry, hotspot, shortcut key | check |
| 1 | Question banks | code |
| 1 | Results slides, review mode | check |
| 2 | Triggers, variables, layers, states | code |
| 2 | Run JavaScript action | missing |
| 2 | Editing every trigger condition | check (upstream issue 97) |
| 2 | Divide, and assign one variable from another | check |
| 3 | Slide master editing, rulers, guides, find and replace | missing (on upstream roadmap) |
| 3 | Spell check as you type | check (upstream issue 149) |
| 3 | Equation editor | missing |
| 3 | Timeline, cue points, motion paths | code |
| 3 | Sliders, dials, hotspots, markers, lightbox, characters | code |
| 3 | Player: menu, glossary, resources, notes, captions, seek bar | code |
| 4 | Screen recording with watch, try and test step slides | missing |
| 4 | Audio and video editing | check |
| 5 | SCORM 1.2 and 2004, xAPI, web publishing | code |
| 5 | cmi5, video, Word publishing | missing (on upstream roadmap) |
| 5 | AICC publishing | missing |
| 5 | Translation export and import (XLIFF) | missing (on upstream roadmap) |
| 6 | Import `.story` and PowerPoint | code |
| 6 | Published output tested against scorm-again | pass, fail and resume verified (1.2, 2004) |

## Why each addition exists

Every feature or UI change answers: what is it for, does it work (and how do we
know), how does it compare with Storyline, and does it follow a standard.
"Tested" means automated tests; nothing below has been tried on Windows yet.

| Addition | Purpose | Verified | Storyline | Standard |
|---|---|---|---|---|
| Answers sent to the LMS | Trainers see which questions people miss | Tested, incl. a scorm-again LMS run in 1.2 and 2004 | Has it | `cmi.interactions` |
| Stop media | Replay narration from the start | Tested | Has it | n/a |
| Divide variables | Averages and percentages | Tested | Has it | n/a |
| "A click continues" on cue points | Click-to-reveal without PowerPoint | Engine tested; editor box untried | Has it | n/a |
| Numeric question | Accept a range of numbers | Tested; editor untried | Has it | SCORM `numeric` |
| Ordering question | Check people know a procedure's steps | Grading tested; screens untried | Has it | SCORM `sequencing` |
| Microphone recording | Narrate without another program | WAV tested; **microphone untried** | Has it | WAV audio |
| PowerPoint narration as voiceover | Keep narration people already recorded | Tested with a made-up deck | Has it | n/a |
| Dashed lines, arrowheads | Decks look as designed | Tested | Has them | SVG |
| Playfair Display, Oswald | Decks keep their typefaces | Your 36-slide deck compared side by side | Fonts ship with output | OFL licence |
| Smaller slide thumbnails | Whole slide visible; they were cut off | Seen cut off before; fix not yet seen | n/a | n/a |
| Trim a video | Cut dead air without another program | Played in a headless browser | Has it (cuts the file; this does not) | Plays a range |
| Chevrons, diamonds and other outlines | Process slides keep their shapes | Tested | Has them | SVG |
| Question editor first on question slides | The thing being edited was off screen | Seen in a screenshot | Opens a question form | n/a |
