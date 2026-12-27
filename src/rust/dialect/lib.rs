// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Shared dialect identity, verification errors and deterministic rendering contracts.
//!
//! This is a small data-schema convention, not a compiler/pass framework. Dialects own their
//! typed schemas and verification; text is rendered for humans and is never parsed back.
#![forbid(unsafe_code)]

use std::fmt;

/// Stable schema namespace. Payload dialects must not contain simulator SDK types.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DialectId(String);

impl DialectId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DialectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Semantic schema version. Verification rejects unsupported major versions explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u16,
    pub minor: u16,
}

impl Version {
    pub const V1_0: Self = Self { major: 1, minor: 0 };

    pub const fn new(major: u16, minor: u16) -> Self {
        Self { major, minor }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// The only construction/execution stages; no dynamically registered passes exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Parse,
    VerifyBindLower,
    Execute,
}

impl Stage {
    pub const ORDERED: [Self; 3] = [Self::Parse, Self::VerifyBindLower, Self::Execute];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Parse => "parse",
            Self::VerifyBindLower => "verify/bind/lower",
            Self::Execute => "execute",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyErrorKind {
    UnknownDialect,
    UnsupportedVersion,
    MissingField,
    InvalidValue,
    Duplicate,
    Conflict,
    OutOfRange,
    Unsupported,
}

impl VerifyErrorKind {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::UnknownDialect => "unknown dialect",
            Self::UnsupportedVersion => "unsupported version",
            Self::MissingField => "missing field",
            Self::InvalidValue => "invalid value",
            Self::Duplicate => "duplicate",
            Self::Conflict => "conflict",
            Self::OutOfRange => "out of range",
            Self::Unsupported => "unsupported",
        }
    }
}

/// Typed verification failure with a deterministic schema path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyError {
    pub kind: VerifyErrorKind,
    pub path: String,
    pub detail: String,
}

impl VerifyError {
    pub fn new(kind: VerifyErrorKind, path: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            kind,
            path: path.into(),
            detail: detail.into(),
        }
    }

    pub fn invalid(path: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(VerifyErrorKind::InvalidValue, path, detail)
    }

    pub fn duplicate(path: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(VerifyErrorKind::Duplicate, path, detail)
    }

    pub fn conflict(path: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(VerifyErrorKind::Conflict, path, detail)
    }

    pub fn out_of_range(path: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(VerifyErrorKind::OutOfRange, path, detail)
    }
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at {}: {}", self.kind.name(), self.path, self.detail)
    }
}

impl std::error::Error for VerifyError {}

/// Implemented by every closed dialect schema.
pub trait Verify {
    fn verify(&self) -> Result<(), VerifyError>;
}

/// Presentation-only deterministic rendering. There is intentionally no parser counterpart.
pub trait Render {
    fn render(&self) -> String;
}

/// Check the common envelope before payload-specific verification.
pub fn verify_envelope(
    actual: &DialectId,
    expected: &DialectId,
    version: Version,
) -> Result<(), VerifyError> {
    if actual != expected {
        return Err(VerifyError::new(
            VerifyErrorKind::UnknownDialect,
            "dialect",
            format!("expected {expected}, got {actual}"),
        ));
    }
    if version.major != Version::V1_0.major || version.minor > Version::V1_0.minor {
        return Err(VerifyError::new(
            VerifyErrorKind::UnsupportedVersion,
            "version",
            format!("supported 1.0, got {version}"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_and_errors_are_typed_and_deterministic() {
        let platform = DialectId::new("platform");
        verify_envelope(&platform, &DialectId::new("platform"), Version::V1_0).unwrap();
        assert!(matches!(
            verify_envelope(&DialectId::new("device"), &platform, Version::V1_0),
            Err(VerifyError {
                kind: VerifyErrorKind::UnknownDialect,
                ..
            })
        ));
        assert!(matches!(
            verify_envelope(&platform, &platform, Version::new(2, 0)),
            Err(VerifyError {
                kind: VerifyErrorKind::UnsupportedVersion,
                ..
            })
        ));
        assert_eq!(
            Stage::ORDERED.map(Stage::name),
            ["parse", "verify/bind/lower", "execute"]
        );
        assert_eq!(Version::V1_0.to_string(), "1.0");
    }
}
