// ICU headers handle the platform's versioned symbol names.
#include <unicode/ucol.h>
#include <unicode/unum.h>

UCollator *yax_open(const char *locale, int *numeric) {
    UErrorCode status = U_ZERO_ERROR;
    UCollator *c = ucol_open(locale, &status);
    if (!c) return NULL;
    ucol_setAttribute(c, UCOL_NORMALIZATION_MODE, UCOL_ON, &status);
    *numeric = ucol_getAttribute(c, UCOL_NUMERIC_COLLATION, &status) == UCOL_ON;
    if (U_FAILURE(status)) { ucol_close(c); return NULL; }
    return c;
}
void yax_close(UCollator *c) { ucol_close(c); }
int32_t yax_key(const UCollator *c, const UChar *s, int32_t n, uint8_t *key, int32_t cap) {
    return ucol_getSortKey(c, s, n, key, cap);
}
int yax_compare(const UCollator *c, const char *a, int32_t n, const char *b, int32_t m) {
    UErrorCode status = U_ZERO_ERROR;
    return ucol_strcollUTF8(c, a, n, b, m, &status);
}
int32_t yax_words(const char *lang, int64_t n, const UChar *rule, int32_t rule_len, UChar *out, int32_t cap) {
    UErrorCode status = U_ZERO_ERROR;
    UNumberFormat *fmt = unum_open(UNUM_SPELLOUT, NULL, 0, lang, NULL, &status);
    if (!fmt) return -1;
    if (rule_len) {
        unum_setTextAttribute(fmt, UNUM_DEFAULT_RULESET, rule, rule_len, &status);
    }
    int32_t len = unum_formatInt64(fmt, n, out, cap, NULL, &status);
    unum_close(fmt);
    return U_FAILURE(status) ? -1 : len;
}

#include <unicode/udat.h>
int32_t yax_date_name(const char *lang, int month, int index, UChar *out, int32_t cap) {
    UErrorCode status = U_ZERO_ERROR;
    UDateFormat *fmt = udat_open(UDAT_DEFAULT, UDAT_DEFAULT, lang, NULL, 0, NULL, 0, &status);
    if (!fmt) return -1;
    int32_t len = udat_getSymbols(fmt, month ? UDAT_MONTHS : UDAT_WEEKDAYS,
                                  index, out, cap, &status);
    udat_close(fmt);
    return U_FAILURE(status) ? -1 : len;
}
