//! Simple Lease-based leader election compatible with Go operator leader election ID.

use chrono::{DateTime, SecondsFormat, Utc};
use kube::Client;
use kube::api::{Api, ApiResource, DynamicObject, Patch, PatchParams, PostParams};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub const LEADER_ELECTION_ID: &str = "736c7673.slv.sh";

pub struct LeaderElector {
    identity: String,
    namespace: String,
    lease_name: String,
    lease_duration_seconds: i64,
    renew_deadline: Duration,
    last_renew: Option<Instant>,
    pub is_leader: bool,
}

fn lease_api(client: &Client, namespace: &str) -> Api<DynamicObject> {
    let resource = ApiResource {
        group: "coordination.k8s.io".to_string(),
        version: "v1".to_string(),
        api_version: "coordination.k8s.io/v1".to_string(),
        kind: "Lease".to_string(),
        plural: "leases".to_string(),
    };
    Api::namespaced_with(client.clone(), namespace, &resource)
}

fn parse_micro_time(value: &Value) -> Option<DateTime<Utc>> {
    value
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
}

impl LeaderElector {
    pub fn new(namespace: &str, lease_name: &str) -> Self {
        let hostname = std::env::var("HOSTNAME").unwrap_or_else(|_| "unknown".to_string());
        Self::with_identity(
            namespace,
            lease_name,
            format!("{hostname}-{}", std::process::id()),
        )
    }

    pub fn with_identity(namespace: &str, lease_name: &str, identity: String) -> Self {
        Self {
            identity,
            namespace: namespace.to_string(),
            lease_name: lease_name.to_string(),
            lease_duration_seconds: 15,
            renew_deadline: Duration::from_secs(10),
            last_renew: None,
            is_leader: false,
        }
    }

    pub async fn renew_or_acquire(&mut self, client: &Client) -> bool {
        if self.is_leader
            && self
                .last_renew
                .is_some_and(|t| t.elapsed() > self.renew_deadline)
        {
            self.is_leader = false;
        }
        let api = lease_api(client, &self.namespace);
        let now = Utc::now();
        let now_str = now.to_rfc3339_opts(SecondsFormat::Micros, true);
        match api.get_opt(&self.lease_name).await {
            Ok(None) => {
                let lease = json!({
                    "apiVersion": "coordination.k8s.io/v1",
                    "kind": "Lease",
                    "metadata": {"name": self.lease_name, "namespace": self.namespace},
                    "spec": {
                        "holderIdentity": self.identity,
                        "leaseDurationSeconds": self.lease_duration_seconds,
                        "acquireTime": now_str,
                        "renewTime": now_str,
                        "leaseTransitions": 0
                    }
                });
                let dynamic: DynamicObject = match serde_json::from_value(lease) {
                    Ok(obj) => obj,
                    Err(_) => return false,
                };
                if api.create(&PostParams::default(), &dynamic).await.is_ok() {
                    self.is_leader = true;
                    self.last_renew = Some(Instant::now());
                    return true;
                }
                false
            }
            Ok(Some(lease)) => {
                let spec = lease.data.get("spec").cloned().unwrap_or_else(|| json!({}));
                let holder = spec
                    .get("holderIdentity")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let duration = spec
                    .get("leaseDurationSeconds")
                    .and_then(Value::as_i64)
                    .unwrap_or(self.lease_duration_seconds);
                let renew_time = spec
                    .get("renewTime")
                    .and_then(parse_micro_time)
                    .unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
                let expired = renew_time + chrono::Duration::seconds(duration) < now;
                if holder == self.identity || holder.is_empty() || expired {
                    let transitions = spec
                        .get("leaseTransitions")
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                        + if holder != self.identity { 1 } else { 0 };
                    let mut new_spec = if spec.is_object() { spec } else { json!({}) };
                    if holder != self.identity {
                        new_spec["acquireTime"] = json!(now_str);
                    }
                    new_spec["holderIdentity"] = json!(self.identity);
                    new_spec["leaseDurationSeconds"] = json!(self.lease_duration_seconds);
                    new_spec["renewTime"] = json!(now_str);
                    new_spec["leaseTransitions"] = json!(transitions);
                    let patch = json!({"spec": new_spec});
                    if api
                        .patch(
                            &self.lease_name,
                            &PatchParams::default(),
                            &Patch::Merge(patch),
                        )
                        .await
                        .is_ok()
                    {
                        self.is_leader = true;
                        self.last_renew = Some(Instant::now());
                        return true;
                    }
                }
                self.is_leader = false;
                false
            }
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lease_identity_is_reported() {
        let elector = LeaderElector::with_identity("ns", LEADER_ELECTION_ID, "host-1".to_string());
        assert_eq!(elector.identity, "host-1");
        assert!(!elector.is_leader);
    }
}
