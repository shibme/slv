{{- define "slv.image" -}}
{{- if and (.Values.image) (not (hasSuffix .Chart.Version .Values.image)) -}}
{{- fail (printf "The image tag must be set to the Chart.Version '%s'" .Chart.Version) -}}
{{- end -}}
{{- if .Values.image -}}
{{- .Values.image -}}
{{- else -}}
{{- printf "%s:%s" (required "imageRepository must be set" .Values.imageRepository) .Chart.AppVersion -}}
{{- end -}}
{{- end -}}

{{- define "slv.env" -}}
{{- with .Values.env -}}
{{ toYaml . }}
{{- end }}
{{- if ne .Values.k8sSecret "" }}
- name: SLV_K8S_ENV_SECRET
  value: {{ .Values.k8sSecret | quote }}
{{- end }}
{{- if ne .Values.secretBinding "" }}
- name: SLV_ENV_SECRET_BINDING
  value: {{ .Values.secretBinding | quote }}
{{- end }}
{{- if eq .Values.mode "operator" }}
- name: SLV_MODE
  value: "k8s_operator"
{{- $webhook := .Values.operator.webhook }}
{{- if not $webhook.enabled }}
- name: SLV_DISABLE_WEBHOOKS
  value: "true"
{{- else if $webhook.disableAutomaticCertManagement }}
- name: SLV_DISABLE_CERT_ROTATION
  value: "true"
{{- else }}
- name: SLV_WEBHOOK_SERVICE_NAME
  value: {{ $webhook.serviceName | quote }}
- name: SLV_WEBHOOK_VWH_NAME
  value: {{ $webhook.validatingWebhookConfigName | quote }}
- name: SLV_WEBHOOK_SECRET_NAME
  value: {{ $webhook.certSecretName | quote }}
{{- end }}
{{- else }}
- name: SLV_MODE
  value: "k8s_job"
{{- end }}
{{- end -}}

{{- define "slv.notes" -}}
SLV Install Successful (mode: {{ .Values.mode }}).

{{ if .Values.secretBinding -}}
SLV opens vaults with the environment in the value "secretBinding".
{{- else -}}
{{- $secret := .Values.k8sSecret | default "slv" -}}
SLV opens vaults with the environment in the secret "{{ $secret }}" of the namespace "{{ .Release.Namespace }}".
If this secret doesn't exist yet, create it now:

  kubectl create secret generic {{ $secret }} -n {{ .Release.Namespace }} --from-literal=SecretKey=SLV_ESK_...

A binding belongs under the key "SecretBinding" instead of "SecretKey".
{{- end }}
{{- end -}}
