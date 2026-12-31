//! The component library page: which reusable components exist in
//! `libraries/ui/`, what each is for, and its API as declared in source.
//!
//! The catalog below supplies names and one-line summaries. Everything else
//! (type parameters, props, refs, events and slots) is read from the
//! formatter-normalized library files, so the page cannot drift from them.

/// One reusable component, in page order.
pub struct Entry {
    pub key: &'static str,
    pub name: &'static str,
    pub module: &'static str,
    pub summary: &'static str,
    /// The demo component exported from `examples/components/KEY.wodget`.
    pub demo: &'static str,
    /// Whether the demo emits `focus_requested`, which its host must handle
    /// with a granted focus capability.
    pub focus: bool,
    /// Frame height in pixels when the demo is embedded in a static page.
    pub height: u32,
}

impl Entry {
    pub fn demo_file(&self) -> String {
        format!("examples/components/{}.wodget", self.key)
    }
}

pub const ENTRIES: &[Entry] = &[
    Entry {
        key: "disclosure",
        name: "Disclosure",
        module: "libraries/ui/disclosure.wodget",
        summary: "Shows and hides a panel behind a button. The caller owns the open flag.",
        demo: "DisclosureDemo",
        focus: false,
        height: 260,
    },
    Entry {
        key: "accordion",
        name: "Accordion",
        module: "libraries/ui/accordion.wodget",
        summary: "Expand one section at a time and move between headings with the arrow keys.",
        demo: "AccordionDemo",
        focus: true,
        height: 310,
    },
    Entry {
        key: "dialog",
        name: "Dialog",
        module: "libraries/ui/dialog.wodget",
        summary: "Show a modal task and return focus to the button that opened it.",
        demo: "DialogDemo",
        focus: true,
        height: 270,
    },
    Entry {
        key: "drawer",
        name: "Drawer",
        module: "libraries/ui/dialog.wodget",
        summary: "Inspect details in a side panel and return to the page when it closes.",
        demo: "DrawerDemo",
        focus: true,
        height: 270,
    },
    Entry {
        key: "live-announcer",
        name: "LiveAnnouncer",
        module: "libraries/ui/live-announcer.wodget",
        summary: "Send polite status updates or urgent alerts to screen readers without moving focus.",
        demo: "LiveAnnouncerDemo",
        focus: false,
        height: 230,
    },
    Entry {
        key: "menu",
        name: "Menu",
        module: "libraries/ui/menu.wodget",
        summary: "Choose a command from a keyboard-operated menu with disabled items.",
        demo: "ActionMenuDemo",
        focus: true,
        height: 310,
    },
    Entry {
        key: "tree-view",
        name: "TreeView",
        module: "libraries/ui/tree-view.wodget",
        summary: "Navigate a hierarchy with arrow keys and keep selection separate from expansion.",
        demo: "TreeViewDemo",
        focus: true,
        height: 340,
    },
    Entry {
        key: "form-field",
        name: "FormField",
        module: "libraries/ui/form-field.wodget",
        summary: "A labelled text input with help text, a validation message, and disabled, read-only and required states.",
        demo: "FormFieldDemo",
        focus: false,
        height: 300,
    },
    Entry {
        key: "date-picker",
        name: "DatePicker",
        module: "libraries/ui/date-picker.wodget",
        summary: "A controlled ISO date input paired with an interactive monthly calendar grid, month/year navigation, and min/max date bounds.",
        demo: "DatePickerDemo",
        focus: false,
        height: 440,
    },
    Entry {
        key: "data-table",
        name: "DataTable",
        module: "libraries/ui/data-table.wodget",
        summary: "A controlled interactive table with sortable column headers, row multi-selection, keyboard-accessible checkboxes, and empty states.",
        demo: "DataTableDemo",
        focus: false,
        height: 460,
    },
    Entry {
        key: "tabs",
        name: "Tabs",
        module: "libraries/ui/tabs.wodget",
        summary: "Keyboard-navigable tabs over keyed items, with manual or automatic activation, vertical orientation and right-to-left support.",
        demo: "TabsDemo",
        focus: true,
        height: 300,
    },
    Entry {
        key: "listbox",
        name: "Listbox",
        module: "libraries/ui/listbox.wodget",
        summary: "A keyed list for single or multiple selection, with range selection and a revision guard for stale range requests.",
        demo: "ListboxDemo",
        focus: false,
        height: 340,
    },
    Entry {
        key: "menu-button",
        name: "MenuButton",
        module: "libraries/ui/menu-button.wodget",
        summary: "A button that opens a menu of keyed actions, including checkable items, with keyboard navigation.",
        demo: "MenuDemo",
        focus: true,
        height: 280,
    },
    Entry {
        key: "combobox",
        name: "Combobox",
        module: "libraries/ui/combobox.wodget",
        summary: "A text input with a filtered option list. Typing never selects; choosing an option does. Supports loading, error and free-text states.",
        demo: "ComboboxDemo",
        focus: false,
        height: 380,
    },
    Entry {
        key: "notices",
        name: "Notices",
        module: "libraries/ui/notices.wodget",
        summary: "A bounded stack of keyed notices with optional actions and timeouts. Notices beyond the visible limit are reported, not silently dropped.",
        demo: "NoticesDemo",
        focus: false,
        height: 360,
    },
    Entry {
        key: "selection-toolbar",
        name: "SelectionToolbar",
        module: "libraries/ui/selection-toolbar.wodget",
        summary: "A toolbar of keyed actions for the current selection that keeps the selection while it is clicked.",
        demo: "SelectionToolbarDemo",
        focus: false,
        height: 200,
    },
    Entry {
        key: "document-outline",
        name: "DocumentOutline",
        module: "libraries/ui/document-outline.wodget",
        summary: "A navigable outline of document headings, indented by level, that marks the current heading and reports the chosen node.",
        demo: "DocumentOutlineDemo",
        focus: false,
        height: 280,
    },
    Entry {
        key: "split-pane",
        name: "SplitPane",
        module: "libraries/ui/split-pane.wodget",
        summary: "Two panes with a divider that resizes by pointer or keyboard. The caller owns the width.",
        demo: "SplitPaneDemo",
        focus: false,
        height: 300,
    },
    Entry {
        key: "comment-composer",
        name: "CommentComposer",
        module: "libraries/ui/comment-composer.wodget",
        summary: "A comment entry with validation and an explicit reset generation for discarding drafts.",
        demo: "CommentComposerDemo",
        focus: false,
        height: 340,
    },
    Entry {
        key: "anchored-popover",
        name: "AnchoredPopover",
        module: "libraries/ui/anchored-popover.wodget",
        summary: "A non-modal popover positioned beside an element or document range. It reports why it closed.",
        demo: "AnchoredPopoverDemo",
        focus: false,
        height: 260,
    },
];

#[derive(Debug, PartialEq)]
pub struct Member {
    /// `prop`, `ref`, `event` or `slot`.
    pub kind: &'static str,
    /// The declaration without its keyword, for example `open: bool`.
    pub signature: String,
}

#[derive(Debug, PartialEq)]
pub struct Api {
    /// Type parameters such as `K: Key`, or empty.
    pub generics: String,
    pub members: Vec<Member>,
}

const KINDS: [&str; 4] = ["prop", "ref", "event", "slot"];

/// Braces outside string literals; library views keep template braces balanced.
fn brace_delta(line: &str) -> i64 {
    let mut delta = 0;
    let mut quoted = false;
    let mut escaped = false;
    for c in line.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '{' if !quoted => delta += 1,
            '}' if !quoted => delta -= 1,
            _ => {}
        }
    }
    delta
}

fn normalize(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .replace(" ? :", "?:")
        .replace("< ", "<")
        .replace(" >", ">")
}

/// The exported component's API, read from its formatted library module.
pub fn api(source: &str, component: &str) -> Result<Api, String> {
    let lines: Vec<&str> = source.lines().collect();
    let prefix = format!("export component {component}");
    let start = lines
        .iter()
        .position(|line| {
            line.trim_start()
                .strip_prefix(&prefix)
                .is_some_and(|rest| rest.starts_with(['<', ' ', '{']))
        })
        .ok_or_else(|| format!("no exported component {component}"))?;
    // The header may span lines when type parameters wrap.
    let mut header = String::new();
    let mut index = start;
    loop {
        let line = lines
            .get(index)
            .ok_or_else(|| format!("unterminated header for {component}"))?;
        header.push_str(line.trim());
        header.push(' ');
        index += 1;
        if line.trim_end().ends_with('{') {
            break;
        }
    }
    let generics = header
        .find('<')
        .zip(header.rfind('>'))
        .filter(|(open, close)| open < close && *close < header.find('{').unwrap_or(header.len()))
        .map(|(open, close)| normalize(&header[open + 1..close]))
        .unwrap_or_default();
    let mut depth = 1i64;
    let mut members = Vec::new();
    let mut pending: Option<(&'static str, String)> = None;
    for line in &lines[index..] {
        if depth <= 0 {
            break;
        }
        let trimmed = line.trim();
        if let Some((kind, mut text)) = pending.take() {
            text.push(' ');
            text.push_str(trimmed);
            if trimmed.ends_with(';') {
                members.push(Member {
                    kind,
                    signature: normalize(text.trim_end_matches(';')),
                });
            } else {
                pending = Some((kind, text));
            }
        } else if depth == 1
            && let Some(kind) = KINDS.iter().find(|kind| {
                trimmed
                    .strip_prefix(**kind)
                    .is_some_and(|r| r.starts_with(' '))
            })
        {
            let text = trimmed[kind.len() + 1..].to_owned();
            if trimmed.ends_with(';') {
                members.push(Member {
                    kind,
                    signature: normalize(text.trim_end_matches(';')),
                });
            } else {
                pending = Some((kind, text));
            }
        }
        depth += brace_delta(line);
    }
    if members.is_empty() {
        return Err(format!(
            "{component} declares no props, refs, events or slots"
        ));
    }
    Ok(Api { generics, members })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../");

    fn library(path: &str) -> String {
        std::fs::read_to_string(format!("{ROOT}{path}"))
            .unwrap()
            .replace("\r\n", "\n")
    }

    #[test]
    fn disclosure_api_matches_its_declarations() {
        let api = api(&library("libraries/ui/disclosure.wodget"), "Disclosure").unwrap();
        assert_eq!(api.generics, "");
        let members: Vec<_> = api
            .members
            .iter()
            .map(|m| format!("{} {}", m.kind, m.signature))
            .collect();
        assert_eq!(
            members,
            [
                "prop open: bool",
                "prop label: text",
                "prop disabled: bool = false",
                "ref panel: element_ref<element>",
                "event changed?: bool",
                "slot content required",
            ]
        );
    }

    #[test]
    fn wrapped_generics_and_types_are_joined() {
        let api = api(&library("libraries/ui/notices.wodget"), "Notices").unwrap();
        assert_eq!(api.generics, "K: Key, T: Wire");
        assert!(api.members.contains(&Member {
            kind: "prop",
            signature: "items: list<Notice<K, T>>".into()
        }));
        assert!(api.members.contains(&Member {
            kind: "slot",
            signature: "timer(identity: NoticeIdentity<K>, deadline: Countdown) required".into()
        }));
    }

    #[test]
    fn every_catalog_entry_is_an_exported_component() {
        for entry in ENTRIES {
            let api = api(&library(entry.module), entry.name)
                .unwrap_or_else(|e| panic!("{}: {e}", entry.module));
            assert!(
                api.members.iter().any(|m| m.kind == "prop"),
                "{}",
                entry.name
            );
        }
        // Private helpers in the same module are not listed.
        assert!(
            api(
                &library("libraries/ui/comment-composer.wodget"),
                "ComposerBody"
            )
            .is_err()
        );
    }

    #[test]
    fn every_catalog_entry_has_a_matching_demo() {
        for entry in ENTRIES {
            let source = library(&entry.demo_file());
            assert!(
                source.contains(&format!("export component {} {{", entry.demo)),
                "{} does not export {}",
                entry.demo_file(),
                entry.demo
            );
            assert!(
                source.contains(&format!("<{}", entry.name)),
                "{} does not render {}",
                entry.demo_file(),
                entry.name
            );
            assert_eq!(
                source.contains("event focus_requested"),
                entry.focus,
                "{}: focus flag disagrees with the demo",
                entry.key
            );
        }
    }

    #[test]
    fn every_library_component_is_in_the_catalog() {
        let dir = format!("{ROOT}libraries/ui");
        for file in std::fs::read_dir(dir).unwrap().flatten() {
            let source = std::fs::read_to_string(file.path()).unwrap();
            for line in source.lines() {
                if let Some(rest) = line.trim_start().strip_prefix("export component ") {
                    let name: String = rest.chars().take_while(|c| c.is_alphanumeric()).collect();
                    assert!(
                        ENTRIES.iter().any(|e| e.name == name),
                        "{name} is missing from the component catalog"
                    );
                }
            }
        }
    }
}
