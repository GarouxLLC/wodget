//! Pure native reference/relationship admission. No DOM identity or effects.
use crate::{
    ast::{Attribute, Type},
    values::references::Kind,
};

pub(crate) fn accepts(tag: &str, attrs: &[Attribute], name: &str, ty: &Type) -> Option<bool> {
    let static_attr = |name| crate::language::template::static_attr(attrs, name);
    let kind = |ty: &Type| match ty {
        Type::ElementRef(kind) => Some(*kind),
        _ => None,
    };
    Some(match name {
        "ref" => {
            let Some(kind) = kind(ty) else {
                return Some(false);
            };
            let input = static_attr("type").unwrap_or("text");
            let role = static_attr("role");
            match kind {
                Kind::Element => true,
                Kind::Focusable => {
                    ["button", "select", "textarea", "summary"].contains(&tag)
                        || tag == "input" && input != "hidden"
                        || attrs.iter().any(|attribute| attribute.name() == "tabindex")
                        || tag == "a"
                            && attrs.iter().any(|a| {
                                a.name().starts_with("route:") || a.name().starts_with("external:")
                            })
                }
                Kind::Labelable => {
                    ["button", "select", "textarea", "meter", "progress"].contains(&tag)
                        || tag == "input" && input != "hidden"
                }
                Kind::TextInput => {
                    tag == "textarea"
                        || tag == "input"
                            && ["text", "search", "tel", "url", "password", "email"]
                                .contains(&input)
                }
                Kind::Popup => {
                    tag == "dialog"
                        || role.is_some_and(|r| {
                            ["listbox", "menu", "tree", "grid", "dialog", "tooltip"].contains(&r)
                        })
                }
                Kind::Option => role == Some("option"),
                Kind::GridCell => role == Some("gridcell"),
                Kind::ScrollContainer => static_attr("scroll-root") == Some("true"),
                Kind::Editor | Kind::Reader => false, // Only a registered host adapter.
            }
        }
        "anchor" => {
            ["aside", "div", "section"].contains(&tag)
                && matches!(ty, Type::Anchor | Type::ElementRef(_))
        }
        "focus-fallback" => {
            *ty == Type::Null
                || kind(ty).is_some_and(|k| k.admits(Kind::Focusable))
                || matches!(ty, Type::Option(inner) if kind(inner).is_some_and(|k| k.admits(Kind::Focusable)))
        }
        "for" => tag == "label" && kind(ty).is_some_and(|k| k.admits(Kind::Labelable)),
        "aria-controls" => match ty {
            Type::List(inner) => **inner == Type::Never || kind(inner).is_some(),
            _ => kind(ty).is_some(),
        },
        "aria-labelledby" | "aria-describedby" => {
            matches!(ty, Type::List(inner) if **inner == Type::Never || kind(inner).is_some())
        }
        "aria-activedescendant" => {
            *ty == Type::Null
                || matches!(kind(ty), Some(Kind::Option | Kind::GridCell))
                || matches!(ty, Type::Option(inner) if matches!(kind(inner), Some(Kind::Option | Kind::GridCell)))
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_reference_kinds_and_relationship_shapes_are_closed() {
        let attribute = |name: &str, value: &str| Attribute::Static {
            span: Default::default(),
            name: name.into(),
            value: value.into(),
        };
        for (tag, attrs, allowed) in [
            (
                "input",
                vec![],
                vec![
                    Kind::Element,
                    Kind::TextInput,
                    Kind::Focusable,
                    Kind::Labelable,
                ],
            ),
            (
                "input",
                vec![attribute("type", "hidden")],
                vec![Kind::Element],
            ),
            ("div", vec![], vec![Kind::Element]),
            (
                "div",
                vec![attribute("role", "option"), attribute("tabindex", "-1")],
                vec![Kind::Element, Kind::Option, Kind::Focusable],
            ),
            (
                "div",
                vec![attribute("role", "listbox")],
                vec![Kind::Element, Kind::Popup],
            ),
            ("a", vec![], vec![Kind::Element]),
        ] {
            for kind in [
                Kind::Element,
                Kind::TextInput,
                Kind::Focusable,
                Kind::Labelable,
                Kind::Option,
                Kind::GridCell,
                Kind::Popup,
                Kind::Editor,
                Kind::ScrollContainer,
            ] {
                assert_eq!(
                    accepts(tag, &attrs, "ref", &Type::ElementRef(kind)),
                    Some(allowed.contains(&kind)),
                    "{tag} {attrs:?} {kind:?}"
                );
            }
        }
        let element = Type::ElementRef(Kind::Element);
        let input = Type::ElementRef(Kind::TextInput);
        for ty in [
            input.clone(),
            Type::Option(Box::new(input.clone())),
            Type::Null,
        ] {
            assert_eq!(accepts("section", &[], "focus-fallback", &ty), Some(true));
        }
        for ty in [
            element.clone(),
            Type::Text,
            Type::List(Box::new(input.clone())),
        ] {
            assert_eq!(accepts("section", &[], "focus-fallback", &ty), Some(false));
        }
        assert_eq!(accepts("label", &[], "for", &input), Some(true));
        assert_eq!(accepts("label", &[], "for", &element), Some(false));
        assert_eq!(accepts("div", &[], "for", &input), Some(false));
        assert_eq!(accepts("div", &[], "aria-controls", &element), Some(true));
        assert_eq!(
            accepts("div", &[], "aria-controls", &Type::Text),
            Some(false)
        );
        assert_eq!(
            accepts("div", &[], "aria-labelledby", &element),
            Some(false)
        );
        assert_eq!(
            accepts(
                "div",
                &[],
                "aria-labelledby",
                &Type::List(Box::new(element.clone()))
            ),
            Some(true)
        );
        assert_eq!(
            accepts("div", &[], "aria-activedescendant", &Type::Null),
            Some(true)
        );
        assert_eq!(
            accepts(
                "div",
                &[],
                "aria-activedescendant",
                &Type::ElementRef(Kind::GridCell)
            ),
            Some(true)
        );
        assert_eq!(
            accepts(
                "div",
                &[],
                "aria-describedby",
                &Type::List(Box::new(Type::Never))
            ),
            Some(true)
        );
        assert_eq!(
            accepts(
                "div",
                &[],
                "aria-activedescendant",
                &Type::Option(Box::new(element))
            ),
            Some(false)
        );
        assert_eq!(
            accepts(
                "div",
                &[],
                "aria-activedescendant",
                &Type::Option(Box::new(Type::ElementRef(Kind::Option)))
            ),
            Some(true)
        );
    }
}
