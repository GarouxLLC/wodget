//! Trusted deployment path, independent of authored routes and asset identities.
use crate::Diagnostic;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplicationBase(String);

impl Default for ApplicationBase {
    fn default() -> Self {
        Self("/".into())
    }
}

impl ApplicationBase {
    pub fn parse(path: &str) -> Result<Self, Diagnostic> {
        if path == "/" {
            return Ok(Self::default());
        }
        if path.len() > crate::limits::base_path_bytes()
            || !path.starts_with('/')
            || !path.ends_with('/')
        {
            return Err(error());
        }
        let parts: Vec<_> = path[1..path.len() - 1].split('/').collect();
        if parts.len() > crate::limits::base_segments()
            || parts.iter().any(|part| {
                part.is_empty()
                    || part.len() > crate::limits::base_segment_bytes()
                    || *part == "."
                    || *part == ".."
                    || !part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            })
        {
            return Err(error());
        }
        Ok(Self(path.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Map a request to its bundle-local absolute path. A prefix is segment-bound.
    pub(crate) fn strip<'a>(&self, path: &'a str) -> Option<&'a str> {
        if self.0 == "/" {
            return path.starts_with('/').then_some(path);
        }
        path.strip_prefix(self.0.trim_end_matches('/'))
            .filter(|rest| rest.starts_with('/'))
    }
}

fn error() -> Diagnostic {
    Diagnostic::new(
        "APPLICATION_BASE",
        "application base must be / or a bounded absolute directory path containing only ASCII letters, digits, -, _ and .; no empty, dot or parent segments",
        0,
        0,
    )
}
