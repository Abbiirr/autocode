//! The extension manifest (SPEC-05), embedded and validated against the runtime tool set.
//! This closes the loop the kernel enforces: every effect a tool emits at runtime must be
//! covered by a declaration here (VC-AC-2), and the manifest is a config_version input.

use auto_ext::manifest::Manifest;

pub const MANIFEST_TOML: &str = include_str!("../manifest.toml");

/// Parse autocode's manifest (panics only on a malformed embedded file — a build-time bug).
pub fn manifest() -> Manifest {
    Manifest::parse(MANIFEST_TOML).expect("embedded manifest is valid TOML")
}

/// A content hash of the manifest — folds into config_version so a changed declaration
/// changes the session's config identity (VC-AC-13 / CF2).
pub fn manifest_hash() -> auto_events::Hash {
    auto_events::digest(MANIFEST_TOML.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools;
    use std::collections::HashSet;

    #[test]
    fn manifest_parses_and_abi_matches() {
        let m = manifest();
        assert_eq!(m.extension.name, "autocode");
        assert!(auto_ext::manifest::abi_compatible(&m.extension.abi));
        assert!(!m.tools.is_empty());
    }

    /// VC-AC-2 substrate: every runtime coding/baseline tool id is declared in the manifest,
    /// and the manifest declares nothing that has no implementation. Declaration ⇔ reality.
    #[test]
    fn manifest_matches_runtime_tools() {
        let m = manifest();
        let declared: HashSet<String> = m.tools.iter().map(|t| t.id.clone()).collect();

        let work = tools::new_work();
        let mut runtime: HashSet<String> = HashSet::new();
        for t in tools::coding_tools(work.clone()) {
            runtime.insert(t.id().0);
        }
        for t in tools::bash_tools() {
            runtime.insert(t.id().0);
        }

        for id in &runtime {
            assert!(declared.contains(id), "runtime tool `{id}` not declared in manifest");
        }
        for id in &declared {
            assert!(
                runtime.contains(id),
                "manifest declares `{id}` with no runtime tool"
            );
        }
    }
}
