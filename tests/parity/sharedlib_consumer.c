#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "slv.h"

static int check_err(const char *label, char *err, int errLen) {
    if (err != NULL && errLen > 0) {
        fprintf(stderr, "%s failed: %.*s\n", label, errLen, err);
        free(err);
        return 0;
    }
    return 1;
}

int main(int argc, char **argv) {
    if (argc != 2) {
        fprintf(stderr, "usage: %s <vaultFile>\n", argv[0]);
        return 2;
    }
    char *err = NULL;
    int errLen = 0;
    SLVPutSecret(argv[1], "CC_SECRET", "from-c", &err, &errLen);
    if (!check_err("put", err, errLen)) return 1;

    char *value = NULL;
    int valueLen = 0;
    SLVGetSecret(argv[1], "CC_SECRET", &value, &valueLen, &err, &errLen);
    if (!check_err("get", err, errLen)) return 1;
    if (value == NULL || valueLen != 6 || memcmp(value, "from-c", 6) != 0) {
        fprintf(stderr, "unexpected value len=%d\n", valueLen);
        return 1;
    }
    free(value);

    char *all = NULL;
    int allLen = 0;
    SLVGetAllSecrets(argv[1], &all, &allLen, &err, &errLen);
    if (!check_err("get-all", err, errLen)) return 1;
    if (all == NULL || allLen == 0) {
        fprintf(stderr, "empty get-all result\n");
        return 1;
    }
    printf("%.*s\n", allLen, all);
    int ok = strstr(all, "\"CC_SECRET\":{}") != NULL;
    free(all);
    if (!ok) {
        fprintf(stderr, "unexpected get-all JSON\n");
        return 1;
    }

    char *missing = NULL;
    int missingLen = 0;
    SLVGetSecret(argv[1], "NOPE", &missing, &missingLen, &err, &errLen);
    if (missing != NULL || missingLen != 0 || err == NULL || errLen == 0) {
        fprintf(stderr, "expected error envelope for missing item\n");
        return 1;
    }
    free(err);
    return 0;
}
