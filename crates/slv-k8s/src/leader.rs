//! Leader election with a Lease. It has the same name as that of the former Go operator, so the
//! two never work at the same time.

use crate::reconcile::explain;
use chrono::{SecondsFormat, Utc};
use kube::Client;
use kube::api::{Api, ApiResource, DynamicObject, Patch, PatchParams, PostParams};
use serde_json::{Value, json};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::time::Duration;
use tokio::time::{Instant, sleep, timeout};

const LEASE_NAME: &str = "736c7673.slv.sh";
/// Others take over when the lease was not renewed for this long.
const LEASE_DURATION: Duration = Duration::from_secs(15);
/// The leader gives up earlier than that, so that there are never two.
const RENEW_DEADLINE: Duration = Duration::from_secs(10);
const RETRY_PERIOD: Duration = Duration::from_secs(2);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(4);

pub struct LeaderElector {
    leases: Api<DynamicObject>,
    namespace: String,
    identity: String,
    /// The latest state of the lease, and since when it is like this. The clocks of two machines
    /// can differ, so only the time that passes here counts.
    seen: Option<(String, Instant)>,
}

impl LeaderElector {
    pub fn new(client: &Client, namespace: &str) -> Self {
        Self::with_identity(client, namespace, new_identity())
    }

    fn with_identity(client: &Client, namespace: &str, identity: String) -> Self {
        let resource = ApiResource {
            group: "coordination.k8s.io".to_string(),
            version: "v1".to_string(),
            api_version: "coordination.k8s.io/v1".to_string(),
            kind: "Lease".to_string(),
            plural: "leases".to_string(),
        };
        Self {
            leases: Api::namespaced_with(client.clone(), namespace, &resource),
            namespace: namespace.to_string(),
            identity,
            seen: None,
        }
    }

    /// Waits until this replica is the leader.
    pub async fn acquire(&mut self) {
        let mut problem = String::new();
        loop {
            match self.try_to_hold().await {
                Ok(true) => return,
                Ok(false) => problem.clear(),
                Err(error) if error != problem => {
                    eprintln!("leader election: {error}");
                    problem = error;
                }
                Err(_) => {}
            }
            sleep(RETRY_PERIOD).await;
        }
    }

    /// Renews the lease, for as long as this replica is the leader.
    pub async fn hold(&mut self) {
        let mut renewed = Instant::now();
        loop {
            sleep(RETRY_PERIOD).await;
            let started = Instant::now();
            match self.try_to_hold().await {
                Ok(true) => renewed = started,
                Ok(false) => return,
                Err(error) => {
                    eprintln!("leader election: {error}");
                    if renewed.elapsed() > RENEW_DEADLINE {
                        return;
                    }
                }
            }
        }
    }

    /// Lets another replica take over at once.
    pub async fn release(&mut self) {
        let release = async {
            let lease = self.leases.get_opt(LEASE_NAME).await?;
            let own = lease.filter(|lease| holder(lease) == self.identity);
            if let Some(lease) = own {
                self.write(&lease, json!({"holderIdentity": ""})).await?;
                println!("released leadership");
            }
            Ok::<_, kube::Error>(())
        };
        match timeout(REQUEST_TIMEOUT, release).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!("leader election: {}", explain(&error)),
            Err(_) => eprintln!("leader election: Kubernetes doesn't answer"),
        }
    }

    async fn try_to_hold(&mut self) -> Result<bool, String> {
        match timeout(REQUEST_TIMEOUT, self.get_or_renew()).await {
            Ok(result) => result.map_err(|error| explain(&error)),
            Err(_) => Err("Kubernetes doesn't answer".to_string()),
        }
    }

    async fn get_or_renew(&mut self) -> Result<bool, kube::Error> {
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true);
        let Some(lease) = self.leases.get_opt(LEASE_NAME).await? else {
            let lease = json!({
                "apiVersion": "coordination.k8s.io/v1",
                "kind": "Lease",
                "metadata": {"name": LEASE_NAME, "namespace": self.namespace},
                "spec": {
                    "holderIdentity": self.identity,
                    "leaseDurationSeconds": LEASE_DURATION.as_secs(),
                    "acquireTime": now,
                    "renewTime": now,
                    "leaseTransitions": 0
                }
            });
            let lease = serde_json::from_value(lease).expect("valid lease");
            let created = self.leases.create(&PostParams::default(), &lease).await;
            return won(created);
        };
        let holder = holder(&lease);
        if holder == self.identity {
            let renewed = self.write(&lease, json!({"renewTime": now})).await;
            return won(renewed);
        }
        let spec = &lease.data["spec"];
        if !holder.is_empty() && !self.is_abandoned(spec) {
            return Ok(false);
        }
        let transitions = spec["leaseTransitions"].as_i64().unwrap_or(0) + 1;
        let taken = json!({
            "holderIdentity": self.identity,
            "leaseDurationSeconds": LEASE_DURATION.as_secs(),
            "acquireTime": now,
            "renewTime": now,
            "leaseTransitions": transitions
        });
        won(self.write(&lease, taken).await)
    }

    /// True if nobody has renewed the lease of another replica for too long.
    fn is_abandoned(&mut self, spec: &Value) -> bool {
        let duration = spec["leaseDurationSeconds"].as_u64();
        let duration = duration.map_or(LEASE_DURATION, Duration::from_secs);
        let state = format!("{} {}", spec["holderIdentity"], spec["renewTime"]);
        match &self.seen {
            Some((seen, since)) if *seen == state => since.elapsed() > duration,
            _ => {
                self.seen = Some((state, Instant::now()));
                false
            }
        }
    }

    /// Fails with a conflict if somebody else has changed the lease in the meantime.
    async fn write(
        &self,
        lease: &DynamicObject,
        spec: Value,
    ) -> Result<DynamicObject, kube::Error> {
        let version = &lease.metadata.resource_version;
        let patch = json!({"metadata": {"resourceVersion": version}, "spec": spec});
        let params = PatchParams::default();
        self.leases
            .patch(LEASE_NAME, &params, &Patch::Merge(&patch))
            .await
    }
}

/// A name for this replica. It must be different for each of them, even if two have the same host.
fn new_identity() -> String {
    let hostname = std::env::var("HOSTNAME").unwrap_or_else(|_| "unknown".to_string());
    let random = RandomState::new().build_hasher().finish();
    format!("{hostname}_{random:016x}")
}

fn holder(lease: &DynamicObject) -> &str {
    lease.data["spec"]["holderIdentity"]
        .as_str()
        .unwrap_or_default()
}

/// False if another replica was faster.
fn won(result: Result<DynamicObject, kube::Error>) -> Result<bool, kube::Error> {
    match result {
        Ok(_) => Ok(true),
        Err(kube::Error::Api(status)) if status.code == 409 => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{MockKubernetes, mock_kubernetes, not_found, sent_body};
    use std::sync::{Arc, Mutex};

    /// A Kubernetes with one lease that behaves like the real one.
    async fn kubernetes_with(lease: Option<Value>) -> (MockKubernetes, Arc<Mutex<Option<Value>>>) {
        let stored = Arc::new(Mutex::new(lease));
        let state = stored.clone();
        let kubernetes = mock_kubernetes(move |request| {
            let mut lease = state.lock().unwrap();
            let sent = sent_body(request);
            let conflict = || (409, json!({"kind": "Status", "code": 409, "reason": "Conflict", "message": "changed"}).to_string());
            match (request.method.as_str(), lease.as_mut()) {
                ("GET", None) => not_found(),
                ("GET", Some(lease)) => (200, lease.to_string()),
                ("POST", None) => {
                    let mut created = sent;
                    created["metadata"]["resourceVersion"] = json!("1");
                    *lease = Some(created);
                    (201, lease.as_ref().unwrap().to_string())
                }
                ("PATCH", Some(lease)) => {
                    let version = lease["metadata"]["resourceVersion"].clone();
                    if sent["metadata"]["resourceVersion"] != version {
                        return conflict();
                    }
                    for (key, value) in sent["spec"].as_object().unwrap() {
                        lease["spec"][key] = value.clone();
                    }
                    let next = version.as_str().unwrap().parse::<u32>().unwrap() + 1;
                    lease["metadata"]["resourceVersion"] = json!(next.to_string());
                    (200, lease.to_string())
                }
                _ => conflict(),
            }
        })
        .await;
        (kubernetes, stored)
    }

    fn elector(kubernetes: &MockKubernetes, identity: &str) -> LeaderElector {
        LeaderElector::with_identity(&kubernetes.client, "slv", identity.to_string())
    }

    #[tokio::test]
    async fn one_replica_leads_and_hands_over() {
        let (kubernetes, stored) = kubernetes_with(None).await;
        let (mut first, mut second) = (elector(&kubernetes, "a"), elector(&kubernetes, "b"));
        assert_eq!(first.try_to_hold().await, Ok(true));
        assert_eq!(second.try_to_hold().await, Ok(false));
        assert_eq!(first.try_to_hold().await, Ok(true), "it renews the lease");

        second.release().await;
        let holder = || stored.lock().unwrap().as_ref().unwrap()["spec"]["holderIdentity"].clone();
        assert_eq!(holder(), "a", "nobody can release the lease of another one");
        first.release().await;
        assert_eq!(holder(), "");
        assert_eq!(second.try_to_hold().await, Ok(true), "without any waiting");
        assert_eq!(first.try_to_hold().await, Ok(false));
        let transitions =
            stored.lock().unwrap().as_ref().unwrap()["spec"]["leaseTransitions"].clone();
        assert_eq!(transitions, 1);
    }

    #[tokio::test]
    async fn an_abandoned_lease_is_taken_over_whatever_the_clocks_say() {
        let lease = |renewed: &str| {
            json!({
                "apiVersion": "coordination.k8s.io/v1", "kind": "Lease",
                "metadata": {"name": LEASE_NAME, "namespace": "slv", "resourceVersion": "5"},
                "spec": {"holderIdentity": "gone", "leaseDurationSeconds": 1, "renewTime": renewed}
            })
        };
        // The clock of the other machine is years behind, but it still renews the lease.
        let (kubernetes, stored) =
            kubernetes_with(Some(lease("2020-01-01T00:00:00.000000Z"))).await;
        let mut elector = elector(&kubernetes, "a");
        assert_eq!(elector.try_to_hold().await, Ok(false));
        sleep(Duration::from_millis(700)).await;
        *stored.lock().unwrap() = Some(lease("2020-01-01T00:00:01.000000Z"));
        assert_eq!(elector.try_to_hold().await, Ok(false));
        sleep(Duration::from_millis(700)).await;
        assert_eq!(
            elector.try_to_hold().await,
            Ok(false),
            "0.7 s are not enough"
        );
        sleep(Duration::from_millis(500)).await;
        assert_eq!(elector.try_to_hold().await, Ok(true));
    }

    #[test]
    fn every_replica_has_a_name_of_its_own() {
        assert_ne!(new_identity(), new_identity());
    }

    #[tokio::test]
    async fn two_replicas_never_win_at_the_same_time() {
        let lease = json!({
            "apiVersion": "coordination.k8s.io/v1", "kind": "Lease",
            "metadata": {"name": LEASE_NAME, "namespace": "slv", "resourceVersion": "5"},
            "spec": {"holderIdentity": ""}
        });
        let (kubernetes, _) = kubernetes_with(Some(lease.clone())).await;
        let seen_by_both: DynamicObject = serde_json::from_value(lease).unwrap();
        let (first, second) = (elector(&kubernetes, "a"), elector(&kubernetes, "b"));
        let first = first
            .write(&seen_by_both, json!({"holderIdentity": "a"}))
            .await;
        let second = second
            .write(&seen_by_both, json!({"holderIdentity": "b"}))
            .await;
        assert!(won(first).unwrap());
        assert!(!won(second).unwrap());
    }
}
