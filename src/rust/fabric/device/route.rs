// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed cold-bound backend and partial-passthrough plans.

use std::fmt;
use std::path::PathBuf;

use crate::{BytePort, CaptureHandle, NullBackend};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendSpec {
    Capture,
    Null,
    Blobs(Vec<u8>),
    /// Canonical virtio-blk image bytes, read and validated by the CLI before construction.
    /// Keeping bytes (not a path) here means fabric/devices perform no host I/O.
    CanonicalVirtioBlk {
        image: Vec<u8>,
    },
    VhostUser {
        socket: PathBuf,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteSelector {
    Alias(String),
    NodePath(String),
    Window { base: u64, size: u64 },
    Port { node_path: String, port: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteTarget {
    Local,
    Host(BackendSpec),
    External { endpoint: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutePlan {
    pub selector: RouteSelector,
    pub target: RouteTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendBinding {
    pub selector: RouteSelector,
    pub spec: BackendSpec,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackendPlan {
    pub bindings: Vec<BackendBinding>,
    pub routes: Vec<RoutePlan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteError {
    InvalidSelector(String),
    ConflictingSelector,
    UnsupportedBackend(&'static str),
    UnmatchedSelector(String),
    UnsupportedRoute,
    InvalidWindow,
    InvalidBackendImage,
}

impl fmt::Display for RouteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSelector(selector) => write!(f, "invalid route selector: {selector}"),
            Self::ConflictingSelector => write!(f, "duplicate backend/route selector"),
            Self::UnsupportedBackend(backend) => write!(f, "unsupported byte backend: {backend}"),
            Self::UnmatchedSelector(selector) => {
                write!(f, "backend selector does not match a device: {selector}")
            }
            Self::UnsupportedRoute => {
                write!(
                    f,
                    "route lowering is unavailable for this construction path"
                )
            }
            Self::InvalidWindow => write!(f, "route window must be non-empty and not overflow"),
            Self::InvalidBackendImage => write!(
                f,
                "canonical-blk image must be non-empty and a multiple of 512 bytes"
            ),
        }
    }
}

impl std::error::Error for RouteError {}

fn validate_selector(selector: &RouteSelector) -> Result<(), RouteError> {
    match selector {
        RouteSelector::Alias(alias) if !alias.is_empty() && !alias.contains('/') => Ok(()),
        RouteSelector::NodePath(path) if path.starts_with('/') && path.len() > 1 => Ok(()),
        RouteSelector::Port { node_path, port }
            if node_path.starts_with('/') && node_path.len() > 1 && !port.is_empty() =>
        {
            Ok(())
        }
        RouteSelector::Window { base, size } if *size != 0 && base.checked_add(*size).is_some() => {
            Ok(())
        }
        RouteSelector::Window { .. } => Err(RouteError::InvalidWindow),
        RouteSelector::Alias(value)
        | RouteSelector::NodePath(value)
        | RouteSelector::Port {
            node_path: value, ..
        } => Err(RouteError::InvalidSelector(value.clone())),
    }
}

impl BackendPlan {
    pub fn validate(&self) -> Result<(), RouteError> {
        let mut selectors: Vec<&RouteSelector> = Vec::new();
        for selector in self
            .bindings
            .iter()
            .map(|binding| &binding.selector)
            .chain(self.routes.iter().map(|route| &route.selector))
        {
            validate_selector(selector)?;
            if selectors.contains(&selector) {
                return Err(RouteError::ConflictingSelector);
            }
            selectors.push(selector);
        }
        Ok(())
    }

    pub fn requires_shared_ram(&self) -> bool {
        self.bindings
            .iter()
            .any(|binding| matches!(binding.spec, BackendSpec::VhostUser { .. }))
            || self.routes.iter().any(|route| {
                matches!(
                    route.target,
                    RouteTarget::Host(BackendSpec::VhostUser { .. })
                )
            })
    }

    pub fn byte_port(&self, path: &str, aliases: &[&str]) -> Result<BytePort, RouteError> {
        let mut bindings = self
            .bindings
            .iter()
            .filter(|binding| match &binding.selector {
                RouteSelector::NodePath(candidate) => candidate == path,
                RouteSelector::Alias(candidate) => aliases.contains(&candidate.as_str()),
                _ => false,
            });
        let binding = bindings.next();
        if bindings.next().is_some() {
            return Err(RouteError::ConflictingSelector);
        }
        match binding.map(|binding| &binding.spec) {
            None | Some(BackendSpec::Capture) => Ok(CaptureHandle::default().into()),
            Some(BackendSpec::Null) => Ok(NullBackend.into()),
            Some(BackendSpec::Blobs(_)) => Err(RouteError::UnsupportedBackend("blobs")),
            Some(BackendSpec::CanonicalVirtioBlk { .. }) => {
                Err(RouteError::UnsupportedBackend("canonical-blk"))
            }
            Some(BackendSpec::VhostUser { .. }) => {
                Err(RouteError::UnsupportedBackend("vhost-user"))
            }
        }
    }
}

/// Prevalidated routing policy. Device slots lower matching selectors to indices at construction.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteTable {
    routes: Vec<RoutePlan>,
}

impl RouteTable {
    pub fn new(routes: Vec<RoutePlan>) -> Result<Self, RouteError> {
        let mut selectors = Vec::new();
        for route in &routes {
            validate_selector(&route.selector)?;
            if selectors.contains(&&route.selector) {
                return Err(RouteError::ConflictingSelector);
            }
            selectors.push(&route.selector);
        }
        Ok(Self { routes })
    }

    pub fn routes(&self) -> &[RoutePlan] {
        &self.routes
    }

    pub fn target(
        &self,
        path: &str,
        base: u64,
        offset: u64,
        width: u32,
        port: Option<&str>,
    ) -> Option<&RouteTarget> {
        let addr = base.checked_add(offset)?;
        let end = addr.checked_add(u64::from(width))?;
        self.routes.iter().find_map(|route| {
            let matches = match &route.selector {
                RouteSelector::NodePath(candidate) => candidate == path,
                RouteSelector::Window { base, size } => {
                    addr >= *base && end <= base.checked_add(*size)?
                }
                RouteSelector::Port {
                    node_path,
                    port: expected,
                } => node_path == path && port == Some(expected.as_str()),
                RouteSelector::Alias(_) => false,
            };
            matches.then_some(&route.target)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_are_validated_and_byte_defaults_are_stable() {
        let plan = BackendPlan::default();
        plan.validate().unwrap();
        assert!(matches!(
            plan.byte_port("/soc/uart", &[]),
            Ok(BytePort::Capture(_))
        ));
        assert!(!plan.requires_shared_ram());
        let conflicting = BackendPlan {
            bindings: vec![
                BackendBinding {
                    selector: RouteSelector::NodePath("/soc/uart".to_string()),
                    spec: BackendSpec::Capture,
                },
                BackendBinding {
                    selector: RouteSelector::Alias("serial0".to_string()),
                    spec: BackendSpec::Null,
                },
            ],
            routes: Vec::new(),
        };
        assert_eq!(
            conflicting.byte_port("/soc/uart", &["serial0"]),
            Err(RouteError::ConflictingSelector)
        );
        let bad = BackendPlan {
            bindings: vec![BackendBinding {
                selector: RouteSelector::NodePath("uart".to_string()),
                spec: BackendSpec::Null,
            }],
            routes: Vec::new(),
        };
        assert!(bad.validate().is_err());
    }

    #[test]
    fn partial_routes_cover_only_selected_windows_and_ports() {
        let table = RouteTable::new(vec![RoutePlan {
            selector: RouteSelector::Window {
                base: 0x1004,
                size: 4,
            },
            target: RouteTarget::External {
                endpoint: "stub".to_string(),
            },
        }])
        .unwrap();
        assert!(table.target("/dev", 0x1000, 4, 4, None).is_some());
        assert!(table.target("/dev", 0x1000, 0, 4, None).is_none());
        assert!(table.target("/dev", 0x1000, 6, 4, None).is_none());
        assert!(table.target("/dev", 0x1000, u64::MAX, 4, None).is_none());
    }
}
