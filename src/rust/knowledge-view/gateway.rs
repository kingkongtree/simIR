// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Typed commercial/hosted gateway policy contract (ADR 0075/0076 Batch E).
//!
//! Local simulator/MCP operation is always complete and offline: entitlement, consent,
//! audit and model flags never gate local correctness. Hosted paid capability requires
//! explicit consent, a paid tier and an audit id; optional small-model output remains
//! non-authoritative and citation-grounded.

use std::fmt::Write as _;

pub const GATEWAY_SCHEMA_ID: &str = "simir.gateway.policy/0.1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostingMode {
    Local,
    Hosted,
}

impl HostingMode {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Hosted => "hosted",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntitlementTier {
    Free,
    Paid,
}

impl EntitlementTier {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::Paid => "paid",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayRequest {
    pub hosting: HostingMode,
    pub tier: EntitlementTier,
    pub consent: bool,
    pub audit_id: Option<String>,
    pub model_id: Option<String>,
    pub upload_trace: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayDenial {
    ConsentRequired,
    EntitlementRequired,
    AuditRequired,
    TraceUploadNotAllowed,
}

impl GatewayDenial {
    pub const fn name(self) -> &'static str {
        match self {
            Self::ConsentRequired => "consent_required",
            Self::EntitlementRequired => "entitlement_required",
            Self::AuditRequired => "audit_required",
            Self::TraceUploadNotAllowed => "trace_upload_not_allowed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayDecision {
    pub allowed: bool,
    pub denials: Vec<GatewayDenial>,
    pub local_core_complete: bool,
    pub model_non_authoritative: bool,
    pub model_citations_required: bool,
    pub selected_model: Option<String>,
}

impl GatewayDecision {
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\"schema\":\"");
        out.push_str(GATEWAY_SCHEMA_ID);
        out.push_str("\",\"allowed\":");
        out.push_str(if self.allowed { "true" } else { "false" });
        out.push_str(",\"denials\":[");
        for (i, denial) in self.denials.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            write_str(&mut out, denial.name());
        }
        out.push_str("],\"local_core_complete\":");
        out.push_str(if self.local_core_complete {
            "true"
        } else {
            "false"
        });
        out.push_str(",\"model_non_authoritative\":");
        out.push_str(if self.model_non_authoritative {
            "true"
        } else {
            "false"
        });
        out.push_str(",\"model_citations_required\":");
        out.push_str(if self.model_citations_required {
            "true"
        } else {
            "false"
        });
        out.push_str(",\"selected_model\":");
        match &self.selected_model {
            Some(model) => write_str(&mut out, model),
            None => out.push_str("null"),
        }
        out.push('}');
        out
    }
}

/// Evaluate a local/hosted request against entitlement, privacy, audit and model rules.
pub fn evaluate(request: &GatewayRequest) -> GatewayDecision {
    let mut denials = Vec::new();
    match request.hosting {
        HostingMode::Local => {
            if request.upload_trace {
                denials.push(GatewayDenial::TraceUploadNotAllowed);
            }
        }
        HostingMode::Hosted => {
            if request.tier != EntitlementTier::Paid {
                denials.push(GatewayDenial::EntitlementRequired);
            }
            if !request.consent {
                denials.push(GatewayDenial::ConsentRequired);
            }
            if request
                .audit_id
                .as_deref()
                .is_none_or(|id| id.trim().is_empty())
            {
                denials.push(GatewayDenial::AuditRequired);
            }
            if request.upload_trace && !request.consent {
                denials.push(GatewayDenial::TraceUploadNotAllowed);
            }
        }
    }
    let allowed = denials.is_empty();
    GatewayDecision {
        allowed,
        denials,
        local_core_complete: true,
        model_non_authoritative: true,
        model_citations_required: true,
        selected_model: if allowed {
            request.model_id.clone()
        } else {
            None
        },
    }
}

fn write_str(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            ch => {
                let _ = write!(out, "{ch}");
            }
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(hosting: HostingMode) -> GatewayRequest {
        GatewayRequest {
            hosting,
            tier: EntitlementTier::Free,
            consent: false,
            audit_id: None,
            model_id: Some("small-router".into()),
            upload_trace: false,
        }
    }

    #[test]
    fn local_core_is_always_complete_without_license_checks() {
        let decision = evaluate(&request(HostingMode::Local));
        assert!(decision.allowed);
        assert!(decision.denials.is_empty());
        assert!(decision.local_core_complete);
        assert!(decision.model_non_authoritative);
        assert_eq!(decision.selected_model.as_deref(), Some("small-router"));
    }

    #[test]
    fn hosted_requires_paid_tier_consent_and_audit() {
        let mut req = request(HostingMode::Hosted);
        let denied = evaluate(&req);
        assert!(!denied.allowed);
        assert_eq!(
            denied.denials,
            vec![
                GatewayDenial::EntitlementRequired,
                GatewayDenial::ConsentRequired,
                GatewayDenial::AuditRequired
            ]
        );
        assert!(denied.selected_model.is_none());
        req.tier = EntitlementTier::Paid;
        req.consent = true;
        req.audit_id = Some("audit-1".into());
        let allowed = evaluate(&req);
        assert!(allowed.allowed);
        assert!(allowed.denials.is_empty());
        assert_eq!(allowed.selected_model.as_deref(), Some("small-router"));
    }

    #[test]
    fn trace_upload_is_never_allowed_locally_and_needs_consent_hosted() {
        let mut local = request(HostingMode::Local);
        local.upload_trace = true;
        let decision = evaluate(&local);
        assert!(!decision.allowed);
        assert_eq!(decision.denials, vec![GatewayDenial::TraceUploadNotAllowed]);
        let mut hosted = request(HostingMode::Hosted);
        hosted.tier = EntitlementTier::Paid;
        hosted.audit_id = Some("audit-2".into());
        hosted.upload_trace = true;
        let decision = evaluate(&hosted);
        assert!(!decision.allowed);
        assert!(decision.denials.contains(&GatewayDenial::ConsentRequired));
        assert!(
            decision
                .denials
                .contains(&GatewayDenial::TraceUploadNotAllowed)
        );
    }

    #[test]
    fn json_contract_is_compact_and_marks_model_non_authoritative() {
        let decision = evaluate(&request(HostingMode::Local));
        let json = decision.to_json();
        assert!(json.starts_with(r#"{"schema":"simir.gateway.policy/0.1""#));
        assert!(json.contains(r#""allowed":true"#));
        assert!(json.contains(r#""model_non_authoritative":true"#));
        assert!(json.contains(r#""model_citations_required":true"#));
        assert!(json.contains(r#""selected_model":"small-router""#));
    }
}
