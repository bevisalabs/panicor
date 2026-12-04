#include "pc_tbs.h"

#include <string.h>

/* One DER header at p (avail bytes): tag and length; returns the header size, 0 if invalid
 * (indefinite or non-minimal lengths, lengths beyond the buffer). */
static size_t hdr(const uint8_t *p, size_t avail, uint8_t *tag, size_t *len)
{
    if (avail < 2) {
        return 0;
    }
    *tag = p[0];
    size_t l = p[1], h = 2;
    if (l & 0x80u) {
        size_t n = l & 0x7fu;
        if (n == 0 || n > 2 || avail < 2 + n) {
            return 0;
        }
        l = 0;
        for (size_t i = 0; i < n; i++) {
            l = (l << 8) | p[2 + i];
        }
        if (l < 0x80u || (n == 2 && l < 0x100u)) {
            return 0; /* not minimal */
        }
        h = 2 + n;
    }
    if (l > avail - h) {
        return 0;
    }
    *len = l;
    return h;
}

/* AlgorithmIdentifier ecdsa-with-SHA256 (no parameters). */
static const uint8_t ECDSA_SHA256[] = {0x30, 0x0a, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02};
/* SubjectPublicKeyInfo of a P-256 key up to the point: id-ecPublicKey, prime256v1, BIT STRING
 * of 66 bytes with 0 unused bits. */
static const uint8_t P256_SPKI[] = {0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02,
                                    0x01, 0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03,
                                    0x42, 0x00};

bool pc_tbs_subject_p256(const uint8_t *tbs, size_t n, uint8_t pub[PC_TBS_PUB_LEN])
{
    const uint8_t *name;
    size_t name_len;
    return pc_tbs_subject_p256_name(tbs, n, pub, &name, &name_len);
}

bool pc_tbs_subject_p256_name(const uint8_t *tbs, size_t n, uint8_t pub[PC_TBS_PUB_LEN], const uint8_t **name,
                              size_t *name_len)
{
    uint8_t tag;
    size_t len, h;
    if (tbs == NULL || pub == NULL || (h = hdr(tbs, n, &tag, &len)) == 0 || tag != 0x30 || h + len != n) {
        return false;
    }
    const uint8_t *p = tbs + h, *end = tbs + n;
    /* version [0] EXPLICIT (optional) */
    if ((h = hdr(p, (size_t)(end - p), &tag, &len)) == 0) {
        return false;
    }
    if (tag == 0xa0) {
        p += h + len;
    }
    /* serialNumber, signature, issuer, validity, subject */
    static const uint8_t want[] = {0x02, 0x30, 0x30, 0x30, 0x30};
    for (size_t i = 0; i < sizeof(want); i++) {
        if ((h = hdr(p, (size_t)(end - p), &tag, &len)) == 0 || tag != want[i]) {
            return false;
        }
        if (i == 1 && (h + len != sizeof(ECDSA_SHA256) || memcmp(p, ECDSA_SHA256, sizeof(ECDSA_SHA256)) != 0)) {
            return false;
        }
        if (i == 4) {
            *name = p;
            *name_len = h + len;
        }
        p += h + len;
    }
    /* subjectPublicKeyInfo */
    if ((size_t)(end - p) < sizeof(P256_SPKI) + PC_TBS_PUB_LEN || memcmp(p, P256_SPKI, sizeof(P256_SPKI)) != 0 ||
        p[sizeof(P256_SPKI)] != 0x04) {
        return false;
    }
    memcpy(pub, p + sizeof(P256_SPKI), PC_TBS_PUB_LEN);
    return true;
}

/* OID 2.5.4.3 (commonName) */
static const uint8_t OID_CN[] = {0x06, 0x03, 0x55, 0x04, 0x03};

bool pc_tbs_name_cn_starts(const uint8_t *name, size_t n, const char *prefix)
{
    uint8_t tag;
    size_t len, h;
    if (name == NULL || prefix == NULL || (h = hdr(name, n, &tag, &len)) == 0 || tag != 0x30 || h + len != n) {
        return false;
    }
    size_t plen = strlen(prefix);
    bool found = false;
    const uint8_t *p = name + h, *end = name + n;
    while (p < end) { /* RelativeDistinguishedName SETs */
        size_t sl, sh = hdr(p, (size_t)(end - p), &tag, &sl);
        if (sh == 0 || tag != 0x31) {
            return false;
        }
        const uint8_t *q = p + sh, *send = p + sh + sl;
        while (q < send) { /* AttributeTypeAndValue SEQUENCEs */
            size_t al, ah = hdr(q, (size_t)(send - q), &tag, &al);
            if (ah == 0 || tag != 0x30) {
                return false;
            }
            const uint8_t *a = q + ah;
            if (al >= sizeof(OID_CN) && memcmp(a, OID_CN, sizeof(OID_CN)) == 0) {
                const uint8_t *v = a + sizeof(OID_CN);
                size_t vl, vh = hdr(v, al - sizeof(OID_CN), &tag, &vl);
                if (vh == 0 || (tag != 0x0c && tag != 0x13) || vh + vl != al - sizeof(OID_CN) || vl < plen ||
                    memcmp(v + vh, prefix, plen) != 0) {
                    return false; /* every CN must carry the prefix: no second, other name */
                }
                found = true;
            }
            q += ah + al;
        }
        p += sh + sl;
    }
    return found;
}
