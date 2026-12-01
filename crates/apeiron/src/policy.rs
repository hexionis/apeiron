//! The policy a repository keeps for itself (REPORTS.md §3.2): how often
//! its data must be verified whole, and how often refs, such as backups or
//! synced folders, must get a new snapshot. Reports check it, wherever the
//! repository is opened. It is one file in the ref `apeiron/policy`, so
//! copies carry it.

use apeiron_core as core;
use apeiron_services as services;
use serde::{Deserialize, Serialize};

use crate::error::{Error, ErrorKind, Result};
use crate::{ListRequest, Repository};

/// The ref the policy is kept in.
pub const POLICY_REF: &str = "apeiron/policy";
const FILE: &str = "policy.json";
const MAX_DAYS: u32 = 36_500;

/// What a repository asks of itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Policy {
    /// The data must be verified whole at least every this many days.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_days: Option<u32>,
    /// Refs that must get a new snapshot at least every so many days.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fresh: Vec<FreshRule>,
}

/// Refs that must get a new snapshot at least every `days` days.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FreshRule {
    /// A ref name, or the start of names followed by `*`, such as
    /// `folder/*` for every synced folder.
    pub refs: String,
    pub days: u32,
}

impl FreshRule {
    pub fn matches(&self, name: &str) -> bool {
        match self.refs.strip_suffix('*') {
            Some(prefix) => name.starts_with(prefix),
            None => self.refs == name,
        }
    }
}

impl Policy {
    /// The days the strictest rule allows `name` without a new snapshot.
    pub fn fresh_days(&self, name: &str) -> Option<u32> {
        self.fresh
            .iter()
            .filter(|r| r.matches(name))
            .map(|r| r.days)
            .min()
    }

    fn check(&self) -> Result<()> {
        let invalid = |m: String| Error::new(ErrorKind::InvalidInput, m);
        let days_ok = |d: u32| (1..=MAX_DAYS).contains(&d);
        if self.verify_days.is_some_and(|d| !days_ok(d)) {
            return Err(invalid(format!("verify days must be 1 to {MAX_DAYS}")));
        }
        for rule in &self.fresh {
            if !days_ok(rule.days) {
                return Err(invalid(format!("days must be 1 to {MAX_DAYS}")));
            }
            let prefix = rule.refs.strip_suffix('*').unwrap_or(&rule.refs);
            if !prefix.is_empty() {
                core::validate_ref_name(prefix.trim_end_matches('/'))?;
            }
        }
        let mut seen: Vec<&str> = self.fresh.iter().map(|r| r.refs.as_str()).collect();
        seen.sort_unstable();
        if seen.windows(2).any(|w| w[0] == w[1]) {
            return Err(invalid("a refs pattern is given twice".to_owned()));
        }
        Ok(())
    }
}

impl Repository {
    /// The repository's policy; empty when none was set.
    pub fn policy(&self) -> Result<Policy> {
        let mut data = Vec::new();
        match self.read_file(
            &ListRequest {
                snapshot: POLICY_REF.to_owned(),
                path: FILE.into(),
            },
            &mut data,
        ) {
            Ok(_) => {}
            Err(e) if e.kind == ErrorKind::NotFound => return Ok(Policy::default()),
            Err(e) => return Err(e),
        }
        serde_json::from_slice(&data).map_err(|e| {
            Error::new(
                ErrorKind::Corrupt,
                format!("{POLICY_REF}/{FILE} is not a policy: {e}"),
            )
        })
    }

    /// Replaces the repository's policy.
    pub fn set_policy(&self, policy: &Policy) -> Result<Policy> {
        let result = (|| {
            policy.check()?;
            let data = serde_json::to_vec_pretty(policy)
                .map_err(|e| Error::new(ErrorKind::Internal, e.to_string()))?;
            let _writer = self.lock_writer();
            let _lock = core::RepoLock::shared(self.path())?;
            let mut core = self.read().reopen()?;
            let stored = services::put_files(
                &mut core,
                POLICY_REF,
                &[(FILE.as_bytes().to_vec(), data)],
                &[],
                "policy",
            );
            *self.write() = core;
            stored?;
            Ok(policy.clone())
        })();
        self.recorded("set-policy", None, Some(POLICY_REF.to_owned()), result)
    }
}
