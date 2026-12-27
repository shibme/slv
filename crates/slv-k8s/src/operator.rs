//! Keeps the secrets of the cluster in step with their vaults.

use crate::OperatorMetrics;
use crate::reconcile::{Failure, Outcome, Vaults, vault_resource};
use futures::StreamExt;
use k8s_openapi::api::core::v1::Secret;
use kube::ResourceExt;
use kube::api::{Api, DynamicObject, PartialObjectMeta};
use kube::runtime::controller::{self, Action, Controller};
use kube::runtime::reflector::ObjectRef;
use kube::runtime::watcher;
use slv_core::crypto::SecretKey;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PARALLEL: u16 = 8;
const FIRST_RETRY: Duration = Duration::from_millis(500);
const LAST_RETRY: Duration = Duration::from_secs(5 * 60);
/// Kubernetes reports every change. This is only in case that one gets lost.
const LOOK_AGAIN: Duration = Duration::from_secs(60 * 60);

/// What the operator hears about a vault. It keeps this for all vaults, so the content is not part of it.
type VaultMeta = PartialObjectMeta<DynamicObject>;

pub(crate) struct Operator {
    vaults: Vaults,
    key: SecretKey,
    metrics: Arc<OperatorMetrics>,
    /// How many times in a row a vault has failed, by namespace and name
    failures: Mutex<HashMap<(String, String), u32>>,
}

impl Operator {
    pub(crate) fn new(vaults: Vaults, key: SecretKey, metrics: Arc<OperatorMetrics>) -> Self {
        Self {
            vaults,
            key,
            metrics,
            failures: Mutex::default(),
        }
    }

    /// Works until it has to stop, and then finishes what it has begun.
    pub(crate) async fn run(
        self: Arc<Self>,
        stop: impl Future<Output = ()> + Send + Sync + 'static,
    ) {
        let client = &self.vaults.client;
        let vaults = Api::<VaultMeta>::all_with(client.clone(), &vault_resource());
        let controller = Controller::new_with(vaults, watcher::Config::default(), vault_resource());
        let known_vaults = controller.store();
        // Only the metadata, because nobody wants all secrets of a cluster in the memory of a pod.
        let secrets = Api::<PartialObjectMeta<Secret>>::all(client.clone());
        // A secret always has the name of its vault. So this also notices when a secret goes away
        // that belonged to somebody else, and that a vault is waiting for.
        let vault_of = move |secret: PartialObjectMeta<Secret>| {
            let namespace = secret.namespace().unwrap_or_default();
            let vault = ObjectRef::new_with(&secret.name_any(), vault_resource());
            let vault = vault.within(&namespace);
            known_vaults.get(&vault).map(|_| vault)
        };
        controller
            .with_config(controller::Config::default().concurrency(PARALLEL))
            .watches(secrets, watcher::Config::default(), vault_of)
            .graceful_shutdown_on(stop)
            .run(reconcile, retry, self.clone())
            .for_each(|result| {
                match result {
                    // `retry` has taken care of it.
                    Ok(_) | Err(controller::Error::ReconcilerFailed(..)) => {}
                    Err(controller::Error::ObjectNotFound(vault)) => {
                        self.forget(vault.namespace.unwrap_or_default(), vault.name);
                    }
                    Err(error) => eprintln!("watch: {error}"),
                }
                std::future::ready(())
            })
            .await;
    }

    fn forget(&self, namespace: String, name: String) {
        let mut failures = self.failures.lock().expect("failures");
        failures.remove(&(namespace, name));
    }
}

async fn reconcile(vault: Arc<VaultMeta>, operator: Arc<Operator>) -> Result<Action, Failure> {
    let (namespace, name) = (vault.namespace().unwrap_or_default(), vault.name_any());
    let vaults = &operator.vaults;
    operator.metrics.reconciles.fetch_add(1, Ordering::Relaxed);
    let Some(current) = vaults.read(&namespace, &name).await? else {
        return Ok(Action::await_change());
    };
    match vaults.write_secret(&current, &operator.key).await {
        Ok(outcome) => {
            if outcome != Outcome::Unchanged {
                println!("{outcome}: {namespace}/{name}");
            }
            vaults.report(&current.vault, None).await?;
            operator.forget(namespace, name);
            Ok(Action::requeue(LOOK_AGAIN))
        }
        Err(failure) => {
            if !failure.conflict
                && let Err(error) = vaults.report(&current.vault, Some(&failure)).await
            {
                eprintln!("failed to update the status of {namespace}/{name}: {error}");
            }
            Err(failure)
        }
    }
}

/// Every failure ends up here.
fn retry(vault: Arc<VaultMeta>, failure: &Failure, operator: Arc<Operator>) -> Action {
    let (namespace, name) = (vault.namespace().unwrap_or_default(), vault.name_any());
    if !failure.conflict {
        eprintln!("reconcile failed for {namespace}/{name}: {failure}");
    }
    let metrics = &operator.metrics;
    metrics.reconcile_errors.fetch_add(1, Ordering::Relaxed);
    metrics.retries.fetch_add(1, Ordering::Relaxed);
    let mut failures = operator.failures.lock().expect("failures");
    let count = failures.entry((namespace, name)).or_default();
    *count += 1;
    Action::requeue(pause_after(*count))
}

/// Twice as long after every failure in a row
fn pause_after(failures: u32) -> Duration {
    let doubled = 2u32.saturating_pow(failures.saturating_sub(1));
    FIRST_RETRY.saturating_mul(doubled).min(LAST_RETRY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reconcile::OwnSecrets;
    use crate::testing::{fixture_slv_and_key, mock_kubernetes, not_found, sent_body};
    use serde_json::json;

    #[test]
    fn pauses_grow_up_to_a_limit() {
        let pauses: Vec<_> = [1, 2, 3, 10, 11, 1000].map(pause_after).into();
        let seconds: Vec<_> = pauses.iter().map(Duration::as_secs_f32).collect();
        assert_eq!(seconds, [0.5, 1.0, 2.0, 256.0, 300.0, 300.0]);
    }

    fn operator(client: &kube::Client, key: SecretKey) -> Arc<Operator> {
        let vaults = Vaults {
            client: client.clone(),
            own_secrets: OwnSecrets::new("default", ["ecc-vault".to_string()]),
            owned: true,
        };
        Arc::new(Operator::new(vaults, key, Arc::default()))
    }

    #[tokio::test]
    async fn a_failure_is_reported_and_tried_again() {
        let (vault, key) = fixture_slv_and_key();
        let answer = json!(vault).to_string();
        let kubernetes = mock_kubernetes(move |request| match request.path.contains("/slvs/") {
            true => (200, answer.clone()),
            false => not_found(),
        })
        .await;
        let operator = operator(&kubernetes.client, key);
        let meta: VaultMeta = serde_json::from_value(json!(vault)).unwrap();
        let meta = Arc::new(meta);

        let result = reconcile(meta.clone(), operator.clone()).await;
        let failure = result.unwrap_err();
        let requests = kubernetes.requests();
        let methods: Vec<_> = requests.iter().map(|r| r.method.as_str()).collect();
        assert_eq!(methods, ["GET", "GET", "PATCH"], "its own secret is safe");
        let reported = &sent_body(&requests[2])["status"]["error"];
        assert_eq!(reported, &failure.to_string());
        for seconds in [0.5, 1.0, 2.0] {
            let action = retry(meta.clone(), &failure, operator.clone());
            assert_eq!(action, Action::requeue(Duration::from_secs_f32(seconds)));
        }
        operator.forget("default".to_string(), "ecc-vault".to_string());
        assert!(operator.failures.lock().unwrap().is_empty());
        let metrics = &operator.metrics;
        assert_eq!(metrics.reconciles.load(Ordering::Relaxed), 1);
        assert_eq!(metrics.reconcile_errors.load(Ordering::Relaxed), 3);
        assert_eq!(metrics.retries.load(Ordering::Relaxed), 3);
    }

    #[tokio::test]
    async fn nothing_happens_to_a_vault_that_is_gone() {
        let (vault, key) = fixture_slv_and_key();
        let kubernetes = mock_kubernetes(|_| not_found()).await;
        let meta: VaultMeta = serde_json::from_value(json!(vault)).unwrap();
        let operator = operator(&kubernetes.client, key);
        let action = reconcile(Arc::new(meta), operator).await.unwrap();
        assert_eq!(action, Action::await_change());
        assert_eq!(kubernetes.requests().len(), 2);
    }
}
