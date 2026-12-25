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
- name: SLV_DISABLE_CERT_ROTATION
  value: {{ .Values.operator.webhook.disableAutomaticCertManagement | quote }}
{{- if not .Values.operator.webhook.disableAutomaticCertManagement }}
- name: SLV_WEBHOOK_SERVICE_NAME
  value: {{ .Values.operator.webhook.serviceName | quote }}
- name: SLV_WEBHOOK_VWH_NAME
  value: {{ .Values.operator.webhook.validatingWebhookConfigName | quote }}
- name: SLV_WEBHOOK_SECRET_NAME
  value: {{ .Values.operator.webhook.certSecretName | quote }}
{{- end }}
{{- else }}
- name: SLV_MODE
  value: "k8s_job"
{{- end }}
{{- end -}}

{{- define "slv.notes" -}}
SLV Install Successful (mode: {{ .Values.mode }}).

{{- if and (empty .Values.k8sSecret) (empty .Values.secretBinding) }}
WARNING: You have not set the value for ".Values.secretBinding" or ".Values.k8sSecret".
SLV will now look for a secret named "slv" in the "{{ .Release.Namespace }}" namespace.
If a secret is not found, SLV will not run as expected and return an error.

Ensure that you have set at least one of the following
- secret key for the environment (under key "SecretKey")
- secret binding for the environment (under key "SecretBinding"),
under the secret name "slv"
in namespace "{{ .Release.Namespace }}"
{{- end -}}

{{- if ne .Values.k8sSecret "" }}
SLV will get the environment secret key/binding from a preloaded kubernetes secret.

Ensure that you have set at least one of the following
- secret binding for the environment (under key "SecretBinding"),
- secret key for the environment (under key "SecretKey")
under the secret name "{{ .Values.k8sSecret }}"
in namespace "{{ .Release.Namespace }}"
{{- end }}
{{- end -}}
