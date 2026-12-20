#ifndef SLV_H
#define SLV_H

#ifdef __cplusplus
extern "C" {
#endif

/*
 * Returned buffers are allocated by the library and must be released with
 * free(). Length fields are byte counts and may be null if the caller does
 * not need the length.
 */
void SLVGetSecret(
    const char *vaultPath,
    const char *secretName,
    char **secretValue,
    int *secretLength,
    char **errMessage,
    int *errLength);

void SLVGetAllSecrets(
    const char *vaultPath,
    char **secretsJson,
    int *secretsJsonLength,
    char **errMessage,
    int *errLength);

void SLVPutSecret(
    const char *vaultPath,
    const char *secretName,
    const char *secretValue,
    char **errMessage,
    int *errLength);

#ifdef __cplusplus
}
#endif

#endif /* SLV_H */
