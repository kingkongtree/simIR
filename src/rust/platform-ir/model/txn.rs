// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

use dialect::{DialectId, Render, Verify, VerifyError, Version, verify_envelope};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxnAccess {
    Read,
    Write,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TxnOutcome {
    Read(u64),
    Write,
    BadAccess,
    Unmapped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteDecision {
    Local,
    Host(String),
    External(String),
}

/// Optional deterministic boundary record. Tracing remains disabled unless explicitly constructed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceTxn {
    pub sequence: u64,
    pub node: String,
    pub access: TxnAccess,
    pub offset: u64,
    pub width: u32,
    pub value: u64,
    pub route: RouteDecision,
    pub outcome: TxnOutcome,
}

impl Verify for DeviceTxn {
    fn verify(&self) -> Result<(), VerifyError> {
        if self.node.is_empty() {
            return Err(VerifyError::invalid("node", "transaction node is empty"));
        }
        if !matches!(self.width, 1 | 2 | 4 | 8) {
            return Err(VerifyError::invalid(
                "width",
                "transaction width must be 1/2/4/8",
            ));
        }
        match (self.access, &self.outcome) {
            (TxnAccess::Read, TxnOutcome::Read(_))
            | (TxnAccess::Write, TxnOutcome::Write)
            | (_, TxnOutcome::BadAccess | TxnOutcome::Unmapped) => Ok(()),
            _ => Err(VerifyError::conflict(
                "outcome",
                "access and outcome kinds disagree",
            )),
        }
    }
}

impl Render for DeviceTxn {
    fn render(&self) -> String {
        format!(
            "txn seq={} node={} access={:?} offset=0x{:x} width={} value=0x{:x} route={:?} outcome={:?}\n",
            self.sequence,
            self.node,
            self.access,
            self.offset,
            self.width,
            self.value,
            self.route,
            self.outcome
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassthroughContract {
    pub dialect: DialectId,
    pub version: Version,
    pub node: String,
    pub ports: Vec<String>,
    pub canonical_fallback: bool,
}

impl PassthroughContract {
    pub const DIALECT: &'static str = "passthrough";

    pub fn new(node: impl Into<String>) -> Self {
        Self {
            dialect: DialectId::new(Self::DIALECT),
            version: Version::V1_0,
            node: node.into(),
            ports: Vec::new(),
            canonical_fallback: false,
        }
    }
}

impl Verify for PassthroughContract {
    fn verify(&self) -> Result<(), VerifyError> {
        verify_envelope(&self.dialect, &DialectId::new(Self::DIALECT), self.version)?;
        if self.node.is_empty() || self.ports.is_empty() {
            return Err(VerifyError::invalid(
                "passthrough",
                "node and at least one port are required",
            ));
        }
        let mut ports = self.ports.clone();
        ports.sort();
        if ports.windows(2).any(|pair| pair[0] == pair[1]) || ports.iter().any(String::is_empty) {
            return Err(VerifyError::duplicate(
                "ports",
                "empty or duplicate passthrough port",
            ));
        }
        Ok(())
    }
}

impl Render for PassthroughContract {
    fn render(&self) -> String {
        format!(
            "; {} dialect v{}; render only\npassthrough node={} ports={:?} canonical_fallback={}\n",
            self.dialect, self.version, self.node, self.ports, self.canonical_fallback
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transaction_and_passthrough_verification_is_fail_closed() {
        let txn = DeviceTxn {
            sequence: 0,
            node: "/device".to_string(),
            access: TxnAccess::Read,
            offset: 0,
            width: 4,
            value: 0,
            route: RouteDecision::Local,
            outcome: TxnOutcome::Read(0),
        };
        txn.verify().unwrap();
        assert!(txn.render().contains("route=Local"));
        let bad = DeviceTxn {
            outcome: TxnOutcome::Write,
            ..txn
        };
        assert!(bad.verify().is_err());
        let mut passthrough = PassthroughContract::new("/device");
        assert!(passthrough.verify().is_err());
        passthrough.ports.push("queue0".to_string());
        passthrough.canonical_fallback = true;
        passthrough.verify().unwrap();
        assert_eq!(passthrough.render(), passthrough.render());
    }
}
