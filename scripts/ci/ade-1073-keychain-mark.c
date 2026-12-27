#include <CoreFoundation/CoreFoundation.h>
#include <Security/Security.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static void check(const char *operation, OSStatus status) {
    if (status != errSecSuccess) {
        fprintf(stderr, "%s OSStatus=%d\n", operation, (int)status);
        exit(1);
    }
}

static CFMutableDictionaryRef selector(const char *service, const char *account) {
    CFMutableDictionaryRef query = CFDictionaryCreateMutable(
        NULL, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    CFStringRef service_name = CFStringCreateWithCString(NULL, service, kCFStringEncodingUTF8);
    CFStringRef account_name = CFStringCreateWithCString(NULL, account, kCFStringEncodingUTF8);
    CFDictionarySetValue(query, kSecClass, kSecClassGenericPassword);
    CFDictionarySetValue(query, kSecAttrService, service_name);
    CFDictionarySetValue(query, kSecAttrAccount, account_name);
    CFDictionarySetValue(query, kSecUseDataProtectionKeychain, kCFBooleanFalse);
    CFRelease(service_name);
    CFRelease(account_name);
    return query;
}

static void scope(CFMutableDictionaryRef query, SecKeychainRef first, SecKeychainRef other) {
    const void *paths[] = {first, other};
    CFArrayRef list = CFArrayCreate(NULL, paths, other ? 2 : 1, &kCFTypeArrayCallBacks);
    CFDictionarySetValue(query, kSecMatchSearchList, list);
    CFRelease(list);
}

static double date(CFDictionaryRef attributes, CFStringRef key) {
    CFTypeRef value = CFDictionaryGetValue(attributes, key);
    if (!value || CFGetTypeID(value) != CFDateGetTypeID()) {
        fputs("expected a Keychain date attribute\n", stderr);
        exit(1);
    }
    return CFDateGetAbsoluteTime((CFDateRef)value);
}

typedef struct {
    OSStatus status;
    CFIndex matches;
    double created;
    double modified;
    long long began;
} Observation;

static Observation observe(SecKeychainRef keychain, SecKeychainRef other,
                           const char *service, const char *account) {
    CFMutableDictionaryRef query = selector(service, account);
    scope(query, keychain, other);
    CFDictionarySetValue(query, kSecMatchLimit, kSecMatchLimitAll);
    CFDictionarySetValue(query, kSecReturnAttributes, kCFBooleanTrue);
    CFTypeRef result = NULL;
    Observation seen = {.began = (long long)CFAbsoluteTimeGetCurrent()};
    seen.status = SecItemCopyMatching(query, &result);
    CFRelease(query);
    if (seen.status != errSecSuccess) {
        if (result) CFRelease(result);
        return seen;
    }
    if (!result || CFGetTypeID(result) != CFArrayGetTypeID()) {
        fputs("expected an array of matching attributes\n", stderr);
        exit(1);
    }
    CFArrayRef items = (CFArrayRef)result;
    seen.matches = CFArrayGetCount(items);
    if (seen.matches == 1) {
        CFDictionaryRef attributes = CFArrayGetValueAtIndex(items, 0);
        if (CFGetTypeID(attributes) != CFDictionaryGetTypeID()) {
            fputs("expected a dictionary of Keychain attributes\n", stderr);
            exit(1);
        }
        const void *returned_service = CFDictionaryGetValue(attributes, kSecAttrService);
        const void *returned_account = CFDictionaryGetValue(attributes, kSecAttrAccount);
        CFMutableDictionaryRef expected = selector(service, account);
        if (CFDictionaryContainsKey(attributes, kSecValueData) ||
            !returned_service || !returned_account ||
            !CFEqual(returned_service, CFDictionaryGetValue(expected, kSecAttrService)) ||
            !CFEqual(returned_account, CFDictionaryGetValue(expected, kSecAttrAccount))) {
            fputs("unexpected result from attributes-only lookup\n", stderr);
            exit(1);
        }
        CFRelease(expected);
        seen.created = date(attributes, kSecAttrCreationDate);
        seen.modified = date(attributes, kSecAttrModificationDate);
    }
    CFRelease(result);
    return seen;
}

static void print_observation(Observation seen) {
    printf("OSStatus=%d matches=%ld created=%.6f modified=%.6f began=%lld usable=%d\n",
           (int)seen.status, (long)seen.matches, seen.created, seen.modified, seen.began,
           seen.status == errSecSuccess && seen.matches == 1 && seen.modified < seen.began);
}

#ifdef WRITER
static const char fixture_passphrase[] = "disposable probe fixture";

static void write_item(SecKeychainRef keychain, const char *operation, const char *service,
                       const char *account, const char *fixture) {
    CFMutableDictionaryRef query = selector(service, account);
    CFDataRef data = CFDataCreate(NULL, (const UInt8 *)fixture, (CFIndex)strlen(fixture));
    if (strcmp(operation, "add") == 0) {
        CFDictionarySetValue(query, kSecUseKeychain, keychain);
        CFDictionarySetValue(query, kSecValueData, data);
        check("add dummy entry", SecItemAdd(query, NULL));
    } else {
        scope(query, keychain, NULL);
        CFMutableDictionaryRef update = CFDictionaryCreateMutable(
            NULL, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
        CFDictionarySetValue(update, kSecValueData, data);
        check("update dummy entry", SecItemUpdate(query, update));
        CFRelease(update);
    }
    CFRelease(data);
    CFRelease(query);
}

int main(int argc, char **argv) {
    if (argc < 3) return 2;
    check("disable interaction", SecKeychainSetUserInteractionAllowed(false));
    SecKeychainRef keychain = NULL;
    const char *operation = argv[1];
    if (strcmp(operation, "create") == 0) {
        check("create disposable Keychain", SecKeychainCreate(
            argv[2], sizeof(fixture_passphrase) - 1, fixture_passphrase, false, NULL, &keychain));
        check("unlock disposable Keychain", SecKeychainUnlock(
            keychain, sizeof(fixture_passphrase) - 1, fixture_passphrase, true));
    } else {
        check("open disposable Keychain", SecKeychainOpen(argv[2], &keychain));
        if (strcmp(operation, "lock") == 0) {
            check("lock disposable Keychain", SecKeychainLock(keychain));
        } else if (argc == 5 && strcmp(operation, "same-tick") == 0) {
            double now = CFAbsoluteTimeGetCurrent();
            double delay = (long long)now + 1.05 - now;
            struct timespec wait = {.tv_sec = (time_t)delay,
                                    .tv_nsec = (long)((delay - (time_t)delay) * 1000000000)};
            if (nanosleep(&wait, NULL) != 0) return 1;
            write_item(keychain, "update", argv[3], argv[4], "first dummy write in tick");
            Observation first = observe(keychain, NULL, argv[3], argv[4]);
            write_item(keychain, "update", argv[3], argv[4], "second dummy write in tick");
            Observation second = observe(keychain, NULL, argv[3], argv[4]);
            print_observation(first);
            print_observation(second);
            if (first.status || second.status || first.matches != 1 || second.matches != 1 ||
                first.began != second.began || (long long)CFAbsoluteTimeGetCurrent() != first.began ||
                first.modified < first.began || second.modified < second.began) {
                fputs("same-tick control inconclusive: both writes must land in the read second\n", stderr);
                return 1;
            }
            printf("same-tick writes: dates_equal=%d usable=0\n", first.modified == second.modified);
        } else if (argc == 6 && (strcmp(operation, "add") == 0 || strcmp(operation, "update") == 0)) {
            write_item(keychain, operation, argv[3], argv[4], argv[5]);
        } else if (argc == 5 && strcmp(operation, "delete") == 0) {
            CFMutableDictionaryRef query = selector(argv[3], argv[4]);
            scope(query, keychain, NULL);
            check("delete dummy entry", SecItemDelete(query));
            CFRelease(query);
        } else {
            return 2;
        }
    }
    CFRelease(keychain);
    return 0;
}
#else
int main(int argc, char **argv) {
    if (argc != 4 && argc != 5) return 2;
    check("disable interaction", SecKeychainSetUserInteractionAllowed(false));
    SecKeychainRef keychain = NULL, other = NULL;
    check("open disposable Keychain", SecKeychainOpen(argv[1], &keychain));
    if (argc == 5) check("open second disposable Keychain", SecKeychainOpen(argv[4], &other));
    SecKeychainStatus flags = 0;
    check("read disposable Keychain state", SecKeychainGetStatus(keychain, &flags));
    printf("unlocked=%d\n", (flags & kSecUnlockStateStatus) != 0);
    print_observation(observe(keychain, other, argv[2], argv[3]));
    if (other) CFRelease(other);
    CFRelease(keychain);
    return 0;
}
#endif
