//! Pure restoration priority. The web host supplies presentation/ownership facts.
//! No DOM lookup or effect is performed by this decision table.
/// Automatic browser effects selected by the trusted target. These identities
/// are target metadata, not author capabilities or runtime permissions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Automatic {
    Modal,
    Mount,
    Popover,
    Validation,
    Drag,
    Native,
    Restore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Choice {
    None,
    Keep,
    Autofocus,
    HostInitial,
    HostRestore,
    Retained,
    Fallback,
    Root,
}

#[derive(Clone, Copy, Default)]
pub struct Facts {
    pub explicit: bool,
    pub current_valid: bool,
    pub owned_before: bool,
    pub retained_valid: bool,
    pub fallback_valid: bool,
    pub root_valid: bool,
    pub autofocus_valid: bool,
    pub host_initial_valid: bool,
    pub host_restore_valid: bool,
}

pub fn restore(f: Facts) -> Choice {
    if f.explicit {
        Choice::None
    } else if f.autofocus_valid {
        Choice::Autofocus
    } else if f.host_initial_valid {
        Choice::HostInitial
    } else if f.current_valid {
        Choice::Keep
    } else if !f.owned_before {
        Choice::None
    } else if f.retained_valid {
        Choice::Retained
    } else if f.host_restore_valid {
        Choice::HostRestore
    } else if f.fallback_valid {
        Choice::Fallback
    } else if f.root_valid {
        Choice::Root
    } else {
        Choice::None
    }
}

pub(crate) fn emit() -> String {
    let choices: Vec<_> = (0..512)
        .map(|bits| {
            restore(Facts {
                explicit: bits & 1 != 0,
                current_valid: bits & 2 != 0,
                owned_before: bits & 4 != 0,
                retained_valid: bits & 8 != 0,
                fallback_valid: bits & 16 != 0,
                root_valid: bits & 32 != 0,
                autofocus_valid: bits & 64 != 0,
                host_initial_valid: bits & 128 != 0,
                host_restore_valid: bits & 256 != 0,
            })
        })
        .collect();
    format!(
        "const focusRestoreTable={};",
        serde_json::to_string(&choices).unwrap()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_focus_is_subordinate_to_explicit_modal_mount_and_valid_current_focus() {
        let mut f = Facts {
            host_initial_valid: true,
            host_restore_valid: true,
            current_valid: true,
            owned_before: true,
            ..Facts::default()
        };
        assert_eq!(restore(f), Choice::HostInitial);
        f.autofocus_valid = true;
        assert_eq!(restore(f), Choice::Autofocus);
        f.explicit = true;
        assert_eq!(restore(f), Choice::None);
        f.explicit = false;
        f.autofocus_valid = false;
        f.host_initial_valid = false;
        assert_eq!(restore(f), Choice::Keep);
        f.current_valid = false;
        assert_eq!(restore(f), Choice::HostRestore);
        f.retained_valid = true;
        assert_eq!(restore(f), Choice::Retained);
        f.owned_before = false;
        assert_eq!(restore(f), Choice::None);
    }
    #[test]
    fn restoration_follows_ownership_and_does_not_override_a_focus_winner() {
        let mut f = Facts {
            retained_valid: true,
            fallback_valid: true,
            root_valid: true,
            ..Facts::default()
        };
        assert_eq!(restore(f), Choice::None, "another actor owned the focus");
        f.owned_before = true;
        assert_eq!(restore(f), Choice::Retained);
        f.retained_valid = false;
        assert_eq!(restore(f), Choice::Fallback);
        f.fallback_valid = false;
        assert_eq!(restore(f), Choice::Root);
        f.root_valid = false;
        assert_eq!(restore(f), Choice::None, "modal can block every candidate");
        f.current_valid = true;
        assert_eq!(
            restore(f),
            Choice::Keep,
            "modal/user focus wins over repair"
        );
        f.autofocus_valid = true;
        assert_eq!(
            restore(f),
            Choice::Autofocus,
            "admitted mount focus precedes repair"
        );
        f.explicit = true;
        assert_eq!(
            restore(f),
            Choice::None,
            "queued explicit command owns focus"
        );
    }
}
