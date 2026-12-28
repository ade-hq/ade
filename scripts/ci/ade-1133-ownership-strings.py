"""Report names and narrow predicates around the packaged ownership dialog."""

import mmap
import re
import sys

TITLE = b"This session belongs to another account"
NAMES = re.compile(
    rb"\b(?:tengu_[a-z0-9_]{1,90}|CLAUDE_CODE_DISABLE_[A-Z0-9_]{1,90}|"
    rb"DISABLE_TELEMETRY|DISABLE_NONESSENTIAL_TRAFFIC|"
    rb"accountUuid|organizationUuid|emailAddress|subscriptionType|organizationType|"
    rb"billingType|sessionOwner|oauthAccount|cachedGrowthBookFeatures|"
    rb"clientData|createdAt|lastModified)\b"
)
COMPARISON = re.compile(
    rb"\b(accountUuid|organizationUuid|emailAddress|subscriptionType|organizationType|"
    rb"billingType)\s*(===|!==|==|!=)\s*[$\w]{1,40}\??\."
    rb"(accountUuid|organizationUuid|emailAddress|subscriptionType|organizationType|billingType)\b"
)


def ownership_windows(binary):
    cursor = 0
    while (title := binary.find(TITLE, cursor)) >= 0:
        yield binary[max(0, title - 16384) : title + len(TITLE) + 16384]
        cursor = title + len(TITLE)


def inspect(binary):
    windows = list(ownership_windows(binary))
    print(f"Embedded title occurrences: {len(windows)}.")
    names = sorted({match.decode("ascii") for window in windows for match in NAMES.findall(window)})
    for name in names:
        print(f"Nearby flag, setting or field: {name}")

    comparisons = sorted({match for window in windows for match in COMPARISON.findall(window)})
    for left, operator, right in comparisons:
        relation = "differs from" if operator.startswith(b"!") else "matches"
        print(f"Nearby comparison: {left.decode('ascii')} {relation} {right.decode('ascii')}.")

    if windows:
        print("These names and comparisons occur near the dialog title. Proximity alone does not establish its condition.")
    else:
        print("No literal title found. The executable does not expose a condition to this inspection.")


with open(sys.argv[1], "rb") as program:
    with mmap.mmap(program.fileno(), 0, access=mmap.ACCESS_READ) as binary:
        inspect(binary)
