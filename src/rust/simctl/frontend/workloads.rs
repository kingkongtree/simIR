// SPDX-FileCopyrightText: 2026 simIR contributors
// SPDX-License-Identifier: Apache-2.0

//! Workload manifest parser for `simir boot --workload NAME` (WORK-01 W1).
//!
//! Flat INI-style file: `[name]` sections with `key = value` lines, full-line `#`
//! comments, no inline comments. Unknown keys/sections, duplicates, empty values and
//! missing required keys fail closed with the 1-based line number.

use std::path::Path;

/// Default manifest location relative to the repository root / working directory.
pub(crate) const DEFAULT_MANIFEST: &str = "tests/linux/workloads.manifest";
/// Default canonical virtio-mmio slot for the root disk on `virt-full`.
pub(crate) const DEFAULT_BACKEND_SELECTOR: &str = "/soc/virtio_mmio@10001000";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkloadEntry {
    pub name: String,
    pub board: Option<String>,
    pub harts: Option<u32>,
    pub profile: Option<String>,
    pub append: String,
    pub stop_marker: String,
    pub backend_selector: String,
    /// Whether the entry requires `--rootfs FILE` (canonical-blk disk).
    pub rootfs: bool,
    /// Whether the entry boots with an empty initramfs when `--initrd` is omitted.
    pub initrd_none: bool,
    pub markers: Vec<String>,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[derive(Default)]
struct SectionBuilder {
    name: String,
    line: usize,
    board: Option<String>,
    harts: Option<u32>,
    profile: Option<String>,
    append: Option<String>,
    stop_marker: Option<String>,
    backend_selector: Option<String>,
    rootfs: Option<String>,
    initrd: Option<String>,
    markers: Option<String>,
}

impl SectionBuilder {
    fn finish(self) -> Result<WorkloadEntry, String> {
        let missing = |key: &str| format!("manifest section [{}]: missing '{key}'", self.name);
        let append = self.append.ok_or_else(|| missing("append"))?;
        let stop_marker = self.stop_marker.ok_or_else(|| missing("stop_marker"))?;
        let markers_raw = self.markers.ok_or_else(|| missing("markers"))?;
        let markers: Vec<String> = markers_raw
            .split(',')
            .map(|m| m.trim().to_string())
            .collect();
        if markers.is_empty() || markers.iter().any(|m| m.is_empty()) {
            return Err(format!(
                "manifest section [{}] line {}: markers must be a comma-separated list of non-empty strings",
                self.name, self.line
            ));
        }
        let rootfs = match self.rootfs.as_deref() {
            None | Some("required") => true,
            Some("none") => false,
            Some(other) => {
                return Err(format!(
                    "manifest section [{}]: rootfs: expected required|none, got '{other}'",
                    self.name
                ));
            }
        };
        let initrd_none = match self.initrd.as_deref() {
            None | Some("none") => true,
            Some("required") => false,
            Some(other) => {
                return Err(format!(
                    "manifest section [{}]: initrd: expected none|required, got '{other}'",
                    self.name
                ));
            }
        };
        Ok(WorkloadEntry {
            name: self.name,
            board: self.board,
            harts: self.harts,
            profile: self.profile,
            append,
            stop_marker,
            backend_selector: self
                .backend_selector
                .unwrap_or_else(|| DEFAULT_BACKEND_SELECTOR.to_string()),
            rootfs,
            initrd_none,
            markers,
        })
    }
}

/// Parse the manifest text into workload entries in file order.
pub(crate) fn parse_workloads(text: &str) -> Result<Vec<WorkloadEntry>, String> {
    let mut entries: Vec<WorkloadEntry> = Vec::new();
    let mut current: Option<SectionBuilder> = None;
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('[') {
            let Some(name) = rest.strip_suffix(']') else {
                return Err(format!("manifest line {line}: expected [name]"));
            };
            if !valid_name(name) {
                return Err(format!(
                    "manifest line {line}: invalid section name '{name}'"
                ));
            }
            if entries.iter().any(|e| e.name == name)
                || current.as_ref().is_some_and(|c| c.name == name)
            {
                return Err(format!("manifest line {line}: duplicate section '{name}'"));
            }
            if let Some(section) = current.take() {
                entries.push(section.finish()?);
            }
            current = Some(SectionBuilder {
                name: name.to_string(),
                line,
                ..SectionBuilder::default()
            });
            continue;
        }
        let Some(section) = current.as_mut() else {
            return Err(format!("manifest line {line}: key outside a [section]"));
        };
        let Some((key, value)) = trimmed.split_once('=') else {
            return Err(format!("manifest line {line}: expected key = value"));
        };
        let key = key.trim();
        let value = value.trim();
        if value.is_empty() {
            return Err(format!("manifest line {line}: empty value for '{key}'"));
        }
        let dup = |field: &str| format!("manifest line {line}: duplicate key '{field}'");
        match key {
            "board" => {
                if section.board.replace(value.to_string()).is_some() {
                    return Err(dup("board"));
                }
            }
            "harts" => {
                if section.harts.is_some() {
                    return Err(dup("harts"));
                }
                let harts = value
                    .parse::<u32>()
                    .map_err(|_| format!("manifest line {line}: harts: bad number: {value}"))?;
                if !(1..=machine::MAX_HARTS).contains(&harts) {
                    return Err(format!(
                        "manifest line {line}: harts: must be in 1..={} (got {harts})",
                        machine::MAX_HARTS
                    ));
                }
                section.harts = Some(harts);
            }
            "profile" => {
                if section.profile.replace(value.to_string()).is_some() {
                    return Err(dup("profile"));
                }
            }
            "append" => {
                if section.append.replace(value.to_string()).is_some() {
                    return Err(dup("append"));
                }
            }
            "stop_marker" => {
                if section.stop_marker.replace(value.to_string()).is_some() {
                    return Err(dup("stop_marker"));
                }
            }
            "backend_selector" => {
                if section
                    .backend_selector
                    .replace(value.to_string())
                    .is_some()
                {
                    return Err(dup("backend_selector"));
                }
            }
            "rootfs" => {
                if section.rootfs.replace(value.to_string()).is_some() {
                    return Err(dup("rootfs"));
                }
            }
            "initrd" => {
                if section.initrd.replace(value.to_string()).is_some() {
                    return Err(dup("initrd"));
                }
            }
            "markers" => {
                if section.markers.replace(value.to_string()).is_some() {
                    return Err(dup("markers"));
                }
            }
            other => {
                return Err(format!("manifest line {line}: unknown key '{other}'"));
            }
        }
    }
    if let Some(section) = current.take() {
        entries.push(section.finish()?);
    }
    if entries.is_empty() {
        return Err("manifest: no workload sections".into());
    }
    Ok(entries)
}

/// Load one named workload entry from a manifest file; unknown names fail closed and
/// list the known names.
pub(crate) fn load_workload(path: &Path, name: &str) -> Result<WorkloadEntry, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read workload manifest {}: {error}", path.display()))?;
    let entries = parse_workloads(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    let known: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
    match entries.into_iter().find(|entry| entry.name == name) {
        Some(entry) => Ok(entry),
        None => Err(format!(
            "workload manifest {}: unknown workload '{name}' (known: {})",
            path.display(),
            known.join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sections_and_defaults() {
        let text = "\
# comment
[base]
append = console=ttyS0 root=/dev/vda rw init=/init
stop_marker = SIMIR_BOOT_OK
markers = SIMIR_BOOT_OK

[kvm-guest]
board = virt-hypervisor-aia-1g
harts = 1
profile = hypervisor-aia
append = console=ttyS0 root=/dev/vda rw init=/init
stop_marker = SIMIR_WORKLOAD_DONE kvm-guest
markers = SIMIR_KVM_GUEST_ENTRY_OK, SIMIR_KVM_HOST_DONE
rootfs = required
initrd = none
backend_selector = /soc/virtio_mmio@10002000
";
        let entries = parse_workloads(text).unwrap();
        assert_eq!(entries.len(), 2);
        let base = &entries[0];
        assert_eq!(base.name, "base");
        assert_eq!(base.board, None);
        assert_eq!(base.backend_selector, DEFAULT_BACKEND_SELECTOR);
        assert!(base.rootfs && base.initrd_none);
        assert_eq!(base.markers, vec!["SIMIR_BOOT_OK"]);
        let kvm = &entries[1];
        assert_eq!(kvm.board.as_deref(), Some("virt-hypervisor-aia-1g"));
        assert_eq!(kvm.harts, Some(1));
        assert_eq!(kvm.profile.as_deref(), Some("hypervisor-aia"));
        assert_eq!(kvm.markers.len(), 2);
        assert_eq!(kvm.backend_selector, "/soc/virtio_mmio@10002000");
    }

    #[test]
    fn fails_closed_on_bad_manifests() {
        for (text, needle) in [
            ("append = x\n", "key outside a [section]"),
            ("[]\n", "invalid section name"),
            ("[a]\n[a]\n", "duplicate section"),
            (
                "[a]\nappend = x\nappend = y\nstop_marker = m\nmarkers = m\n",
                "duplicate key 'append'",
            ),
            ("[a]\nappend = x\nstop_marker = m\n", "missing 'markers'"),
            (
                "[a]\nappend = x\nstop_marker = m\nmarkers = m\nbogus = 1\n",
                "unknown key 'bogus'",
            ),
            (
                "[a]\nappend = x\nstop_marker = m\nmarkers = m\nrootfs = maybe\n",
                "rootfs: expected required|none",
            ),
            (
                "[a]\nappend = x\nstop_marker = m\nmarkers = m\ninitrd = maybe\n",
                "initrd: expected none|required",
            ),
            (
                "[a]\nappend = x\nstop_marker = m\nmarkers = ,\n",
                "markers must be",
            ),
            (
                "[a]\nappend = x\nstop_marker = m\nmarkers = m\nharts = 99\n",
                "harts: must be in 1..=8",
            ),
            ("", "no workload sections"),
        ] {
            let err = parse_workloads(text).unwrap_err();
            assert!(err.contains(needle), "{text:?}: {err}");
        }
    }
}
