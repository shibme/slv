---
sidebar_position: 4
---

# Job / CronJob

## Overview

The **SLV Job** is a one-time runner that reconciles all existing SLV secrets. It is particularly useful when you prefer more control over the reconciliation process or when running a continuous operator is not feasible.

When a **schedule** is provided, the same reconciliation process is executed periodically as a **CronJob**.

---

## Behavior

- **Creation:** If an `SLV` object exists but its corresponding secret does not, a new secret is created.
- **Update:** If both the `SLV` object and the secret exist but differ, the secret is updated.
- **Deletion:** If a secret exists but its corresponding `SLV` object does not, the secret is deleted.

When run as a CronJob, the same behavior is applied during each scheduled execution.

---

## Installation

Deploy the SLV Job easily using the official Helm chart:

```bash
helm repo add slv https://slv.sh/charts
helm repo update
helm upgrade --install slv slv/slv --set mode=job --set job.name=my-job-$(date +%s)
```

> **Note:** The `job.name` is overridden to ensure uniqueness for each Helm upgrade.
> 
> By default, SLV expects a secret named `slv` in the release namespace, containing either a `SecretKey` or a `SecretBinding`.

---

## Helm Chart Values

| Parameter | Description | Default |
| --- | --- | --- |
| `mode` | Execution mode: `operator`, `job`, or `cronjob`. Set to `job` or `cronjob` for this chart mode. | `operator` |
| `secretBinding` | Secret binding string for the environment. | None |
| `k8sSecret` | Name of the Kubernetes Secret containing the `SecretKey` or `SecretBinding`. If unset, SLV looks for a secret named `slv`. | `""` |
| `image` | Full image URL including tag. Tag must match the chart version. | `ghcr.io/__SLV_REPOSITORY__:<CHART_VERSION>` |
| `imageRepository` | Image repository used with the chart app version when `image` is not set. | `ghcr.io/__SLV_REPOSITORY__` |
| `job.resource` | CPU and memory resource limits/requests for job pods. | `250m` CPU, `250Mi` Memory |
| `cronjob.resource` | CPU and memory resource limits/requests for cronjob pods. | `250m` CPU, `250Mi` Memory |
| `labels` | Additional labels for the resources. | None |
| `podLabels` | Additional labels for the pods. | None |
| `podAnnotations` | Additional annotations for the pods. | `{}` |
| `nodeSelector` | Node selector for scheduling SLV pods on specific nodes. | `{}` |
| `affinity` | Pod affinity/anti-affinity rules for scheduling SLV pods. | `{}` |
| `tolerations` | Tolerations for scheduling SLV pods on tainted nodes. | `[]` |
| `env` | Environment variables to be set for the SLV container. | `{}` |
| `serviceAccount.create` | Whether to create the ServiceAccount. | `true` |
| `serviceAccount.name` | Name of the ServiceAccount. | `"slv-serviceaccount"` |
| `serviceAccount.labels` | Labels to be added to the ServiceAccount. | `{}` |
| `serviceAccount.annotations` | Annotations to be added to the ServiceAccount. | `{}` |
| `job.name` | Name of the one-shot Job. | `"slv-job"` |
| `job.backoffLimit` | Number of retries if the job fails. | `4` |
| `job.ttlSecondsAfterFinished` | Time to retain job resource after completion (seconds). | `3600` |
| `cronjob.name` | Name of the CronJob. | `"slv-cronjob"` |
| `cronjob.schedule` | Cron expression to run as a CronJob. | `"0 * * * *"` |
| `cronjob.backoffLimit` | Number of retries if the cronjob run fails. | `4` |
| `cronjob.ttlSecondsAfterFinished` | Time to retain cronjob Job resources after completion (seconds). | `3600` |

---

## Minimum Permissions for the Job

If you are managing RBAC manually, here are the minimal permissions required:

```yaml
rules:
  - apiGroups: ["slv.sh"]
    resources: ["slvs"]
    verbs: ["get", "list", "update"]
  - apiGroups: [""]
    resources: ["secrets"]
    verbs: ["get", "create", "list", "update", "delete"]
  - apiGroups: [""]
    resources: ["configmaps"]
    verbs: ["get", "create", "update"]
```

> **Tip:** The default permissions are cluster-wide but can be scoped to a specific namespace as needed.

---

## Example Usage

### Run as a Job

#### Preload the Environment Secret

```bash
kubectl create secret generic slv -n slv --from-literal=SecretKey=SLV_ESK_AEAEKAAATI5CXB7QMFSUGY4RUT6UTUSK7SGMIECTJKRTQBFY6BN5ZV5M5XGF6DWLV2RVCJJSMXH43DJ6A5TK7Y6L6PYEMCDGQRBX46GUQPUIYUQ
```

#### Deploy the SLV Job

```bash
helm upgrade --install slv slv/slv --namespace slv --create-namespace --set mode=job --set job.name=my-job-$(date +%s)
```

#### Apply an SLV Object

```bash
kubectl apply -f https://slv.sh/k8s/samples/pets.slv.yaml
```

#### Run the Job Again (if needed)

```bash
helm upgrade --install slv slv/slv --namespace slv --create-namespace --set mode=job --set job.name=my-job-$(date +%s)
```

#### Retrieve the Corresponding Secret

```bash
kubectl get secret pets -n slv -o jsonpath='{.data.mycat}' | base64 --decode
```
Expected Output:
```
Kuwan
```

---

### Run as a CronJob

#### Preload the Environment Secret

```bash
kubectl create secret generic slv -n slv --from-literal=SecretKey=SLV_ESK_AEAEKAAATI5CXB7QMFSUGY4RUT6UTUSK7SGMIECTJKRTQBFY6BN5ZV5M5XGF6DWLV2RVCJJSMXH43DJ6A5TK7Y6L6PYEMCDGQRBX46GUQPUIYUQ
```

#### Deploy as CronJob

Specify a cron schedule (e.g., every hour):

```bash
helm upgrade --install slv slv/slv --set mode=cronjob --set cronjob.schedule="0 * * * *"
```

#### Apply an SLV Object

```bash
kubectl apply -f https://slv.sh/k8s/samples/pets.slv.yaml
```

#### Retrieve the Corresponding Secret

After waiting for the schedule to trigger reconciliation:

```bash
kubectl get secret pets -n slv -o jsonpath='{.data.mycat}' | base64 --decode
```
Expected Output:
```
Kuwan
```




