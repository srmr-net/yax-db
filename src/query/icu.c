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

// Read both the offset and short name at the supplied UTC instant. ICU
// otherwise silently substitutes GMT for an unrecognized system zone.
#include <unicode/ucal.h>
#include <unicode/uenum.h>
#include <unicode/ustring.h>
static int32_t zone_info(const UChar *id, int32_t len, UDate instant,
                         int32_t *minutes, UChar *out, int32_t cap) {
    UErrorCode status = U_ZERO_ERROR;
    UCalendar *cal = ucal_open(id, len, "en_US", UCAL_GREGORIAN, &status);
    if (!cal) return -1;
    ucal_setMillis(cal, instant, &status);
    int32_t raw = ucal_get(cal, UCAL_ZONE_OFFSET, &status);
    int32_t dst = ucal_get(cal, UCAL_DST_OFFSET, &status);
    *minutes = (raw + dst) / 60000;
    // CLDR sometimes has a short name only in the region using it.
    const char *locales[] = {"en_US", "en_GB", "en_IN"};
    int32_t n = 0;
    for (int i = 0; i < 3 && U_SUCCESS(status); ++i) {
        n = ucal_getTimeZoneDisplayName(cal, dst ? UCAL_SHORT_DST : UCAL_SHORT_STANDARD,
                                        locales[i], out, cap, &status);
        if (U_FAILURE(status) || n <= 3 || out[0] != 'G' || out[1] != 'M' || out[2] != 'T') break;
    }
    ucal_close(cal);
    return U_FAILURE(status) ? -1 : n;
}

int32_t yax_zone(const UChar *id, int32_t len, UDate instant, int32_t *minutes,
                 UChar *out, int32_t cap) {
    UErrorCode status = U_ZERO_ERROR;
    if (len == 2 && id[0] <= 127 && id[1] <= 127) {
        // A territory selects a name for the existing offset, never a shift.
        char region[] = {(char)id[0], (char)id[1], 0};
        UEnumeration *zones = ucal_openTimeZoneIDEnumeration(
            UCAL_ZONE_TYPE_CANONICAL_LOCATION, region, NULL, &status);
        if (!zones) return -1;
        const UChar *zone;
        int32_t n = -1;
        while ((zone = uenum_unext(zones, &len, &status))) {
            int32_t offset;
            UChar candidate[64];
            int32_t size = zone_info(zone, len, instant, &offset, candidate, 64);
            // Several zones may share an offset. Prefer a concise local
            // abbreviation over a longer regional or numeric display name.
            if (size > 0 && size <= cap && offset == *minutes && (n < 0 || size < n)) {
                u_memcpy(out, candidate, size);
                n = size;
                if (n <= 3) break;
            }
        }
        uenum_close(zones);
        return n;
    }
    UChar canonical[128];
    UBool system = 0;
    ucal_getCanonicalTimeZoneID(id, len, canonical, 128, &system, &status);
    if (U_FAILURE(status) || !system) return -1;
    return zone_info(id, len, instant, minutes, out, cap);
}
