// Evaluated in the vendor's own top-level document. The only returned data is
// a fixed status or the two numbers from the Token Plan usage response.
(start) => {
  if (
    location.origin !== "https://modelstudio.console.alibabacloud.com" ||
    !/^\/ap-southeast-1\/subscription\/token-plan(?:\/|$)/.test(
      location.pathname,
    )
  ) {
    return "off_page";
  }

  const signIn = Array.from(document.querySelectorAll("iframe[src]")).some(
    (frame) => {
      const url = new URL(frame.src);
      if (
        url.origin !== "https://passport.alibabacloud.com" ||
        url.pathname !== "/mini_login.htm"
      ) {
        return false;
      }
      const { width, height } = frame.getBoundingClientRect();
      return (
        width > 1 &&
        height > 1 &&
        getComputedStyle(frame).visibility === "visible"
      );
    },
  );
  if (signIn) return "sign_in";

  const helperUrl = performance
    .getEntriesByType("resource")
    .map(({ name }) => new URL(name))
    .find(
      (url) =>
        url.origin === "https://g.alicdn.com" &&
        !url.username &&
        !url.password &&
        /^\/bailian-fe\/bailian-site-fe\/\d+\.\d+\.\d+(?:[-.][\w.-]+)?\/assets\/fetcher\.js$/.test(
          url.pathname,
        ),
    );
  if (!helperUrl) {
    return document.readyState === "complete" ? "unavailable" : "loading";
  }
  if (!start) return "ready";
  if (globalThis.__adeQwenRead?.result === null) return "busy";

  const unavailable = { state: "unavailable" };
  const deadlineMs = 3500;
  const requestJson = async (url, options) => {
    const control = new AbortController();
    const deadline = setTimeout(() => control.abort(), deadlineMs);
    try {
      const response = await fetch(url, {
        ...options,
        credentials: "include",
        redirect: "error",
        signal: control.signal,
      });
      return {
        status: response.status,
        body: response.ok ? await response.json() : null,
      };
    } finally {
      clearTimeout(deadline);
    }
  };
  const read = async () => {
    let importDeadline;
    const helper = await Promise.race([
      import(helperUrl.origin + helperUrl.pathname),
      new Promise((resolve) => {
        importDeadline = setTimeout(() => resolve(null), deadlineMs);
      }),
    ]).finally(() => clearTimeout(importDeadline));
    if (helper === null) return unavailable;

    const api = "zeldaHttp.apikeyMgr./tokenplan/personal/api/v2/usage";
    const metadata = helper.o();
    const region = helper.n({}, api);
    if (
      metadata?.protocol !== "V2" ||
      metadata?.console !== "ONE_CONSOLE" ||
      metadata?.domain !== location.hostname ||
      metadata?.feURL !== location.href ||
      region !== "ap-southeast-1"
    ) {
      return unavailable;
    }

    const endpoint = new URL(
      "https://bailian-singapore-cs.alibabacloud.com/data/api.json",
    );
    endpoint.search = new URLSearchParams({
      api,
      action: "IntlBroadScopeAspnGateway",
      product: globalThis.g_config?.AliyunProduct ?? "sfm_bailian",
      _v: globalThis.g_config?.version ?? "",
    });
    const config = globalThis.ALIYUN_CONSOLE_CONFIG;
    const query = async () => {
      const { status, body } = await requestJson(endpoint, {
        method: "POST",
        body: new URLSearchParams({
          params: JSON.stringify({
            Api: api,
            V: "1.0",
            Data: { cornerstoneParam: metadata },
          }),
          sec_token: config?.SEC_TOKEN ?? "",
          region,
        }),
      });
      const result = body?.data?.DataV2?.data ?? body?.data?.data?.DataV2?.data;
      const code =
        result?.code ??
        result?.errorCode ??
        body?.data?.ErrorCode ??
        body?.code;
      if (
        status === 401 ||
        /ConsoleNeedLogin|Login\.(?:NotLogined|Inconsistent)/.test(code)
      ) {
        return "sign_in";
      }
      if (
        /securitytoken.*expired|sectoken.*expired|invalidsecuritytoken|invalidsectoken|token_expired/i.test(
          code,
        )
      ) {
        return "renew";
      }
      return result?.success === true ? result.data : null;
    };

    let data = await query();
    if (data === "renew") {
      const risk = globalThis.RISK_INFO;
      if (!config || typeof risk?.GETUA !== "function") return unavailable;
      const renewal = new URL("/tool/user/info.json", location.origin);
      renewal.search = new URLSearchParams({
        sec_token: config.SEC_TOKEN ?? "",
        umid: risk.UMID ?? "",
        collina: risk.GETUA() ?? "",
      });
      const { status, body } = await requestJson(renewal);
      if (status === 401) return { state: "sign_in" };
      const next = body?.data?.secToken;
      if (typeof next !== "string" || next.length === 0) return unavailable;
      config.SEC_TOKEN = next;
      data = await query();
    }
    if (data === "sign_in") return { state: "sign_in" };

    const rawPercent = data?.per1MonthPercentage;
    const fraction =
      typeof rawPercent === "string" && /^\d+(?:\.\d+)?$/.test(rawPercent)
        ? Number(rawPercent)
        : rawPercent;
    if (!Number.isFinite(fraction) || fraction < 0 || fraction > 1) {
      return unavailable;
    }

    const reset = data?.per1MonthResetTime;
    let resetMs;
    if (typeof reset === "number" || /^\d{10,13}$/.test(reset)) {
      const amount = Number(reset);
      resetMs = amount < 1e11 ? amount * 1000 : amount;
    } else if (typeof reset === "string") {
      const zoned = /(?:Z|[+-]\d\d:\d\d)$/.test(reset);
      resetMs = Date.parse(reset.replace(" ", "T") + (zoned ? "" : "+08:00"));
    }
    const now = Date.now();
    if (!(resetMs > now && resetMs <= now + 40 * 86400_000)) return unavailable;
    return {
      state: "month",
      used_percent: fraction * 100,
      resets_at_ms: resetMs,
    };
  };

  const slot = { result: null };
  globalThis.__adeQwenRead = slot;
  void read().then(
    (value) => {
      slot.result = value;
    },
    () => {
      slot.result = unavailable;
    },
  );
  return "started";
};
