//! Turns a vault in the cluster into the secret that it describes.

use k8s_openapi::ByteString;
use k8s_openapi::api::core::v1::Secret;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference};
use kube::Client;
use kube::api::{
    Api, ApiResource, DeleteParams, DynamicObject, Patch, PatchParams, PostParams, Preconditions,
};
use serde_json::{Value, json};
use slv_core::config;
use slv_core::crypto::SecretKey;
use slv_core::vaults::Vault;
use std::collections::BTreeMap;
use std::fmt;

const GROUP: &str = "slv.sh";
const KIND: &str = "SLV";
/// The version of SLV that has written the secret
const VERSION_ANNOTATION: &str = "slv.sh/version";
/// `kubectl apply` keeps a copy of the vault here. On the secret, it would mislead `kubectl`.
const LAST_APPLIED_ANNOTATION: &str = "kubectl.kubernetes.io/last-applied-configuration";
const DEFAULT_TYPE: &str = "Opaque";

pub(crate) fn vault_resource() -> ApiResource {
    ApiResource {
        group: GROUP.to_string(),
        version: "v1".to_string(),
        api_version: format!("{GROUP}/v1"),
        kind: KIND.to_string(),
        plural: "slvs".to_string(),
    }
}

/// Why a vault has not become a secret, in words for the person who reads the status of the vault.
#[derive(Debug)]
pub(crate) struct Failure {
    reason: String,
    /// Somebody else was faster. That is worth another try, but no message.
    pub(crate) conflict: bool,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for Failure {}

impl From<String> for Failure {
    fn from(reason: String) -> Self {
        Self {
            reason,
            conflict: false,
        }
    }
}

impl From<kube::Error> for Failure {
    fn from(error: kube::Error) -> Self {
        Self {
            reason: explain(&error),
            conflict: matches!(&error, kube::Error::Api(status) if status.code == 409),
        }
    }
}

/// What Kubernetes says about an error, without the internals of the client.
pub(crate) fn explain(error: &kube::Error) -> String {
    match error {
        kube::Error::Api(status) if status.message.is_empty() => status.reason.clone(),
        kube::Error::Api(status) => status.message.clone(),
        other => other.to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Created,
    Updated,
    Replaced,
    Unchanged,
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Outcome::Created => "Created secret",
            Outcome::Updated => "Updated secret",
            Outcome::Replaced => "Replaced secret",
            Outcome::Unchanged => "No update required for secret",
        })
    }
}

/// The secrets that SLV itself needs. A vault with the name of one of them would replace it.
#[derive(Clone, Debug)]
pub(crate) struct OwnSecrets {
    namespace: String,
    names: Vec<String>,
}

impl OwnSecrets {
    pub(crate) fn new(namespace: &str, names: impl Into<Vec<String>>) -> Self {
        Self {
            namespace: namespace.to_string(),
            names: names.into(),
        }
    }

    pub(crate) fn check(&self, vault: &DynamicObject) -> Result<(), Failure> {
        let name = vault.metadata.name.clone().unwrap_or_default();
        if vault.metadata.namespace.as_ref() == Some(&self.namespace) && self.names.contains(&name)
        {
            return Err(Failure::from(format!(
                "SLV needs the secret {name} in this namespace itself, so the vault must have another name"
            )));
        }
        Ok(())
    }
}

/// The namespace and the name of a vault, and of its secret.
pub(crate) fn place(object: &DynamicObject) -> Result<(&str, &str), Failure> {
    match (&object.metadata.namespace, &object.metadata.name) {
        (Some(namespace), Some(name)) => Ok((namespace, name)),
        _ => Err(Failure::from(
            "the vault has no name or no namespace".to_string(),
        )),
    }
}

fn owner_reference(object: &DynamicObject) -> Result<OwnerReference, Failure> {
    let (_, name) = place(object)?;
    let uid = object.metadata.uid.clone();
    Ok(OwnerReference {
        api_version: format!("{GROUP}/v1"),
        kind: KIND.to_string(),
        name: name.to_string(),
        uid: uid.ok_or_else(|| Failure::from("the vault has no UID".to_string()))?,
        controller: Some(true),
        block_owner_deletion: Some(true),
    })
}

/// The secret as the vault describes it.
fn desired_secret(object: &DynamicObject, key: &SecretKey, owned: bool) -> Result<Secret, Failure> {
    let (namespace, name) = place(object)?;
    let value = serde_json::to_value(object).map_err(|e| e.to_string())?;
    let mut vault = Vault::from_value(&value).map_err(|e| e.to_string())?;
    vault.unlock(key).map_err(|e| e.to_string())?;
    let values = vault.get_all_values().map_err(|e| e.to_string())?;
    let data: BTreeMap<_, _> = values
        .into_iter()
        .map(|(name, value)| (name, ByteString(value)))
        .collect();

    let mut annotations = object.metadata.annotations.clone().unwrap_or_default();
    annotations.remove(LAST_APPLIED_ANNOTATION);
    annotations.insert(VERSION_ANNOTATION.to_string(), config::VERSION.to_string());
    let secret_type = object
        .data
        .get("type")
        .and_then(Value::as_str)
        .filter(|secret_type| !secret_type.is_empty())
        .unwrap_or(DEFAULT_TYPE);
    let owner = owned.then(|| owner_reference(object)).transpose()?;
    Ok(Secret {
        metadata: ObjectMeta {
            name: Some(name.to_string()),
            namespace: Some(namespace.to_string()),
            annotations: Some(annotations),
            owner_references: owner.map(|owner| vec![owner]),
            ..Default::default()
        },
        type_: Some(secret_type.to_string()),
        // Kubernetes leaves out what is empty, and this will be compared with what it returns.
        data: (!data.is_empty()).then_some(data),
        ..Default::default()
    })
}

/// Fails if the secret belongs to somebody else. Otherwise, the vault becomes its owner, if it wants to be.
fn take_over(
    secret: &mut Secret,
    vault_name: &str,
    owner: Option<OwnerReference>,
) -> Result<(), Failure> {
    let mut references = secret.metadata.owner_references.take().unwrap_or_default();
    if let Some(controller) = references.iter().find(|r| r.controller == Some(true)) {
        // The vault was deleted and applied again. Kubernetes has not cleaned up yet, and need not do so.
        let same_vault = controller.kind == KIND
            && controller.api_version.split('/').next() == Some(GROUP)
            && controller.name == vault_name;
        if !same_vault {
            return Err(Failure::from(format!(
                "the secret {vault_name} is already controlled by {}/{}",
                controller.kind, controller.name
            )));
        }
    }
    if let Some(owner) = owner
        && !references.contains(&owner)
    {
        references.retain(|r| r.controller != Some(true) && r.uid != owner.uid);
        references.push(owner);
    }
    secret.metadata.owner_references = (!references.is_empty()).then_some(references);
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Change {
    Nothing,
    Update(Secret),
    /// Kubernetes never lets anybody change this part of a secret. It has to be deleted and made anew.
    Replace(Secret),
}

/// Compares everything but the version of SLV that has written the secret. During an update, the old
/// and the new operator run at the same time, and would go on correcting each other.
fn is_same(secret: &Secret, existing: &Secret) -> bool {
    let mut secret = secret.clone();
    let annotations = existing.metadata.annotations.as_ref();
    if let Some(version) = annotations.and_then(|all| all.get(VERSION_ANNOTATION))
        && let Some(annotations) = &mut secret.metadata.annotations
    {
        annotations.insert(VERSION_ANNOTATION.to_string(), version.clone());
    }
    secret == *existing
}

/// What has to happen to a secret that is already there.
fn change_for(existing: &Secret, desired: Secret) -> Result<Change, Failure> {
    let mut secret = existing.clone();
    let vault_name = desired.metadata.name.unwrap_or_default();
    let owner = desired.metadata.owner_references.and_then(|mut o| o.pop());
    take_over(&mut secret, &vault_name, owner)?;
    secret.metadata.annotations = desired.metadata.annotations;
    secret.type_ = desired.type_;
    secret.data = desired.data;
    if is_same(&secret, existing) {
        return Ok(Change::Nothing);
    }
    let new_type = secret.type_ != existing.type_;
    let frozen = existing.immutable == Some(true) && secret.data != existing.data;
    if !new_type && !frozen {
        return Ok(Change::Update(secret));
    }
    let ObjectMeta {
        name,
        namespace,
        labels,
        annotations,
        owner_references,
        ..
    } = secret.metadata;
    Ok(Change::Replace(Secret {
        metadata: ObjectMeta {
            name,
            namespace,
            labels,
            annotations,
            owner_references,
            ..Default::default()
        },
        type_: secret.type_,
        data: secret.data,
        ..Default::default()
    }))
}

/// A vault and the secret of the same name, if there is one
pub(crate) struct Current {
    pub(crate) vault: DynamicObject,
    secret: Option<Secret>,
}

/// The vaults of a cluster and their secrets
pub(crate) struct Vaults {
    pub(crate) client: Client,
    pub(crate) own_secrets: OwnSecrets,
    /// Whether a secret goes away along with its vault
    pub(crate) owned: bool,
}

impl Vaults {
    fn api(&self, namespace: &str) -> Api<DynamicObject> {
        Api::namespaced_with(self.client.clone(), namespace, &vault_resource())
    }

    fn secrets(&self, namespace: &str) -> Api<Secret> {
        Api::namespaced(self.client.clone(), namespace)
    }

    /// Reads a vault and its secret. There is nothing to do for a vault that is being deleted, because
    /// its secret must not come back or get an owner again.
    ///
    /// The secret has to be read first. When Kubernetes deletes a vault, it marks the vault before it
    /// touches the secret. So if this finds a secret that was touched, it also finds the mark. And if
    /// the secret is touched later, its version doesn't match any more, and it can't be written.
    pub(crate) async fn read(
        &self,
        namespace: &str,
        name: &str,
    ) -> Result<Option<Current>, Failure> {
        let secret = self.secrets(namespace).get_opt(name).await?;
        let vault = self.api(namespace).get_opt(name).await?;
        Ok(vault
            .filter(|vault| vault.metadata.deletion_timestamp.is_none())
            .map(|vault| Current { vault, secret }))
    }

    /// Makes the secret of a vault what the vault says.
    pub(crate) async fn write_secret(
        &self,
        current: &Current,
        key: &SecretKey,
    ) -> Result<Outcome, Failure> {
        let vault = &current.vault;
        self.own_secrets.check(vault)?;
        let (namespace, name) = place(vault)?;
        let secrets = self.secrets(namespace);
        let desired = desired_secret(vault, key, self.owned)?;
        let params = PostParams::default();
        let Some(existing) = &current.secret else {
            secrets.create(&params, &desired).await?;
            return Ok(Outcome::Created);
        };
        match change_for(existing, desired)? {
            Change::Nothing => Ok(Outcome::Unchanged),
            Change::Update(secret) => {
                secrets.replace(name, &params, &secret).await?;
                Ok(Outcome::Updated)
            }
            Change::Replace(secret) => {
                let only_this_one = DeleteParams {
                    preconditions: Some(Preconditions {
                        uid: existing.metadata.uid.clone(),
                        resource_version: existing.metadata.resource_version.clone(),
                    }),
                    ..Default::default()
                };
                secrets.delete(name, &only_this_one).await?;
                secrets.create(&params, &secret).await?;
                Ok(Outcome::Replaced)
            }
        }
    }

    /// Writes the reason of a failure into the status of a vault, or removes it, if that is not
    /// what it says already.
    pub(crate) async fn report(
        &self,
        vault: &DynamicObject,
        failure: Option<&Failure>,
    ) -> Result<(), Failure> {
        let current = vault.data["status"]["error"].as_str().unwrap_or_default();
        let reason = failure.map(ToString::to_string);
        if current == reason.as_deref().unwrap_or_default() {
            return Ok(());
        }
        let (namespace, name) = place(vault)?;
        let status = Patch::Merge(json!({"status": {"error": reason}}));
        let params = PatchParams::default();
        match self
            .api(namespace)
            .patch_status(name, &params, &status)
            .await
        {
            // The vault was deleted in the meantime.
            Err(kube::Error::Api(status)) if status.code == 404 => Ok(()),
            result => Ok(result.map(|_| ())?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{
        MockKubernetes, Request, fixture_slv_and_key, mock_kubernetes, not_found, sent_body,
    };

    fn owner(kind: &str, name: &str, uid: &str, controller: bool) -> OwnerReference {
        OwnerReference {
            api_version: if kind == KIND { "slv.sh/v1" } else { "v1" }.to_string(),
            kind: kind.to_string(),
            name: name.to_string(),
            uid: uid.to_string(),
            controller: Some(controller),
            block_owner_deletion: None,
        }
    }

    /// The secret of the vault in the fixture, as Kubernetes returns it.
    fn existing(owned: bool) -> (Secret, Secret) {
        let (object, key) = fixture_slv_and_key();
        let desired = desired_secret(&object, &key, owned).unwrap();
        let mut existing = desired.clone();
        existing.metadata.uid = Some("uid-secret".to_string());
        existing.metadata.resource_version = Some("7".to_string());
        (existing, desired)
    }

    #[test]
    fn a_vault_describes_its_secret() {
        let (mut object, key) = fixture_slv_and_key();
        object.metadata.annotations = Some(BTreeMap::from([
            ("team".to_string(), "web".to_string()),
            (LAST_APPLIED_ANNOTATION.to_string(), "{}".to_string()),
        ]));
        object.metadata.labels = Some(BTreeMap::from([("app".to_string(), "x".to_string())]));
        let secret = desired_secret(&object, &key, true).unwrap();
        let annotations = secret.metadata.annotations.unwrap();
        assert_eq!(annotations["team"], "web");
        assert_eq!(annotations[VERSION_ANNOTATION], config::VERSION);
        assert_eq!(annotations.len(), 2, "not the copy that kubectl keeps");
        assert_eq!(secret.metadata.labels, None);
        assert_eq!(secret.type_.as_deref(), Some("Opaque"));
        assert_eq!(secret.metadata.owner_references.unwrap()[0].uid, "uid-ecc");

        object.data["type"] = json!("kubernetes.io/tls");
        let secret = desired_secret(&object, &key, false).unwrap();
        assert_eq!(secret.type_.as_deref(), Some("kubernetes.io/tls"));
        assert_eq!(secret.metadata.owner_references, None);
    }

    #[test]
    fn only_real_differences_lead_to_a_change() {
        let (secret, desired) = existing(true);
        assert_eq!(
            change_for(&secret, desired.clone()).unwrap(),
            Change::Nothing
        );

        let mut other = secret.clone();
        other.metadata.labels = Some(BTreeMap::from([("keep".to_string(), "me".to_string())]));
        assert_eq!(
            change_for(&other, desired.clone()).unwrap(),
            Change::Nothing
        );
        other.data = Some(BTreeMap::from([("x".to_string(), ByteString(vec![1]))]));
        let Change::Update(update) = change_for(&other, desired.clone()).unwrap() else {
            panic!("the values have to be restored");
        };
        assert_eq!(update.data, desired.data);
        assert_eq!(update.metadata.labels, other.metadata.labels);
        assert_eq!(update.metadata.resource_version.as_deref(), Some("7"));

        // This is from another version, but still right.
        let version = |secret: &mut Secret, version: &str| {
            let annotations = secret.metadata.annotations.as_mut().unwrap();
            annotations.insert(VERSION_ANNOTATION.to_string(), version.to_string());
        };
        let mut older = secret.clone();
        version(&mut older, "v0.0.1");
        assert_eq!(
            change_for(&older, desired.clone()).unwrap(),
            Change::Nothing
        );
        older.data = None;
        let Change::Update(update) = change_for(&older, desired.clone()).unwrap() else {
            panic!("the values have to be restored");
        };
        assert_eq!(update.metadata.annotations, desired.metadata.annotations);
        let mut without = secret.clone();
        without.metadata.annotations = None;
        assert!(matches!(
            change_for(&without, desired.clone()).unwrap(),
            Change::Update(_)
        ));

        // A job doesn't own its secrets. The operator takes them over, even if nothing else differs.
        let mut from_job = secret.clone();
        from_job.metadata.owner_references = None;
        assert!(matches!(
            change_for(&from_job, desired).unwrap(),
            Change::Update(_)
        ));
    }

    #[test]
    fn a_secret_is_made_anew_when_kubernetes_allows_no_change() {
        let (secret, desired) = existing(true);
        let mut other_type = secret.clone();
        other_type.type_ = Some("kubernetes.io/basic-auth".to_string());
        other_type.metadata.labels = Some(BTreeMap::from([("keep".to_string(), "me".to_string())]));
        let Change::Replace(new) = change_for(&other_type, desired.clone()).unwrap() else {
            panic!("the type of a secret can't be changed");
        };
        assert_eq!(new.type_, desired.type_);
        assert_eq!(new.metadata.labels, other_type.metadata.labels);
        assert_eq!(new.metadata.uid, None);
        assert_eq!(new.metadata.resource_version, None);

        let mut frozen = secret;
        frozen.immutable = Some(true);
        assert_eq!(
            change_for(&frozen, desired.clone()).unwrap(),
            Change::Nothing
        );
        frozen.data = None;
        assert!(matches!(
            change_for(&frozen, desired).unwrap(),
            Change::Replace(Secret {
                immutable: None,
                ..
            })
        ));
    }

    #[test]
    fn a_secret_of_somebody_else_is_left_alone() {
        let (secret, desired) = existing(true);
        let with = |owners: Vec<OwnerReference>| {
            let mut secret = secret.clone();
            secret.metadata.owner_references = Some(owners);
            change_for(&secret, desired.clone())
        };
        let refused = with(vec![owner("Certificate", "web", "1", true)]).unwrap_err();
        assert_eq!(
            refused.to_string(),
            "the secret ecc-vault is already controlled by Certificate/web"
        );
        assert!(with(vec![owner(KIND, "another-vault", "1", true)]).is_err());

        // This is the same vault, before it was deleted and applied again.
        let Change::Update(update) = with(vec![
            owner("ConfigMap", "other", "2", false),
            owner(KIND, "ecc-vault", "old", true),
        ])
        .unwrap() else {
            panic!("the vault has to take over its secret");
        };
        let owners = update.metadata.owner_references.unwrap();
        assert_eq!(owners.len(), 2);
        assert_eq!(owners[0].name, "other");
        assert_eq!(owners[1].uid, "uid-ecc");

        // The same goes for a job, but it leaves the owners as they are.
        let (_, desired) = existing(false);
        let mut taken = secret.clone();
        taken.metadata.owner_references = Some(vec![owner("Certificate", "web", "1", true)]);
        assert!(change_for(&taken, desired.clone()).is_err());
        assert_eq!(change_for(&secret, desired).unwrap(), Change::Nothing);
    }

    #[test]
    fn a_vault_must_not_replace_what_slv_needs() {
        let (mut vault, _) = fixture_slv_and_key();
        let own_secrets = OwnSecrets::new("slv", ["slv".to_string(), "cert".to_string()]);
        let mut check = |namespace: &str, name: &str| {
            vault.metadata.namespace = Some(namespace.to_string());
            vault.metadata.name = Some(name.to_string());
            own_secrets.check(&vault).is_ok()
        };
        assert!(!check("slv", "slv"));
        assert!(!check("slv", "cert"));
        assert!(check("slv", "shop"));
        assert!(check("web", "slv"));
    }

    fn vaults(kubernetes: &MockKubernetes) -> Vaults {
        Vaults {
            client: kubernetes.client.clone(),
            own_secrets: OwnSecrets::new("slv", ["slv".to_string()]),
            owned: true,
        }
    }

    /// A cluster with this vault, and maybe a secret of the same name
    async fn cluster_with(vault: &DynamicObject, secret: Option<&Secret>) -> MockKubernetes {
        let vault = json!(vault).to_string();
        let secret = secret.map(|secret| json!(secret).to_string());
        mock_kubernetes(move |request| match request.method.as_str() {
            "GET" if request.path.contains("/slvs/") => (200, vault.clone()),
            "GET" => secret
                .clone()
                .map_or_else(not_found, |secret| (200, secret)),
            "DELETE" => (
                200,
                r#"{"kind": "Status", "status": "Success"}"#.to_string(),
            ),
            _ => (201, request.body.clone()),
        })
        .await
    }

    async fn read_and_write(kubernetes: &MockKubernetes, key: &SecretKey) -> Option<Outcome> {
        let vaults = vaults(kubernetes);
        let current = vaults.read("default", "ecc-vault").await.unwrap()?;
        Some(vaults.write_secret(&current, key).await.unwrap())
    }

    fn methods(requests: &[Request]) -> Vec<&str> {
        requests.iter().map(|r| r.method.as_str()).collect()
    }

    #[tokio::test]
    async fn writes_only_what_is_necessary() {
        let (vault, key) = fixture_slv_and_key();
        let (secret, _) = existing(true);

        let kubernetes = cluster_with(&vault, None).await;
        let outcome = read_and_write(&kubernetes, &key).await;
        assert_eq!(outcome, Some(Outcome::Created));
        let requests = kubernetes.requests();
        assert_eq!(methods(&requests), ["GET", "GET", "POST"]);
        assert_eq!(requests[2].path, "/api/v1/namespaces/default/secrets");
        let created = sent_body(&requests[2]);
        assert_eq!(created["metadata"]["ownerReferences"][0]["uid"], "uid-ecc");

        let kubernetes = cluster_with(&vault, Some(&secret)).await;
        let outcome = read_and_write(&kubernetes, &key).await;
        assert_eq!(outcome, Some(Outcome::Unchanged));
        assert_eq!(methods(&kubernetes.requests()), ["GET", "GET"]);

        let mut changed = secret.clone();
        changed.data = None;
        let kubernetes = cluster_with(&vault, Some(&changed)).await;
        let outcome = read_and_write(&kubernetes, &key).await;
        assert_eq!(outcome, Some(Outcome::Updated));
        let written = sent_body(&kubernetes.requests()[2]);
        assert_eq!(written["metadata"]["resourceVersion"], "7");

        let mut other_type = secret;
        other_type.type_ = Some("example.com/other".to_string());
        let kubernetes = cluster_with(&vault, Some(&other_type)).await;
        let outcome = read_and_write(&kubernetes, &key).await;
        assert_eq!(outcome, Some(Outcome::Replaced));
        let requests = kubernetes.requests();
        assert_eq!(methods(&requests), ["GET", "GET", "DELETE", "POST"]);
        assert_eq!(
            sent_body(&requests[2])["preconditions"],
            json!({"uid": "uid-secret", "resourceVersion": "7"})
        );
    }

    #[tokio::test]
    async fn a_vault_that_is_being_deleted_keeps_its_hands_off() {
        let (mut vault, key) = fixture_slv_and_key();
        let now = json!("2026-12-27T00:00:00Z");
        vault.metadata.deletion_timestamp = Some(serde_json::from_value(now).unwrap());
        let mut orphan = existing(true).0;
        orphan.metadata.owner_references = None;
        for secret in [None, Some(&orphan)] {
            let kubernetes = cluster_with(&vault, secret).await;
            assert_eq!(read_and_write(&kubernetes, &key).await, None);
            // The other way round, a deletion in between would go unnoticed.
            let requests = kubernetes.requests();
            assert_eq!(methods(&requests), ["GET", "GET"]);
            assert!(requests[0].path.contains("/secrets/"));
            assert!(requests[1].path.contains("/slvs/"));
        }
    }

    #[tokio::test]
    async fn the_status_has_the_latest_reason_in_plain_words() {
        let (mut vault, _) = fixture_slv_and_key();
        let answer = json!(vault).to_string();
        let kubernetes = mock_kubernetes(move |_| (200, answer.clone())).await;
        let vaults = vaults(&kubernetes);
        let refused = kube::Error::Api(Box::new(
            serde_json::from_value(json!({
                "message": "secrets \"x\" is forbidden", "reason": "Forbidden", "code": 403
            }))
            .unwrap(),
        ));
        let failure = Failure::from(refused);
        assert!(!failure.conflict);
        let other = Failure::from("another reason".to_string());
        vaults.report(&vault, Some(&failure)).await.unwrap();
        vault.data["status"] = json!({"error": "secrets \"x\" is forbidden"});
        vaults.report(&vault, Some(&failure)).await.unwrap();
        vaults.report(&vault, Some(&other)).await.unwrap();
        vaults.report(&vault, None).await.unwrap();
        vault.data["status"] = json!({});
        vaults.report(&vault, None).await.unwrap();

        let requests = kubernetes.requests();
        assert!(requests.iter().all(|r| r.path.ends_with("/status")));
        let errors: Vec<_> = requests
            .iter()
            .map(|r| sent_body(r)["status"]["error"].clone())
            .collect();
        let first = json!("secrets \"x\" is forbidden");
        assert_eq!(errors, [first, json!("another reason"), Value::Null]);
    }
}
