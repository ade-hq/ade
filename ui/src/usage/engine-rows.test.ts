import { flush } from "solid-js";
import { afterEach, expect, test } from "vitest";
import type {
  Local_models_device as Device,
  Local_models_engine as EngineRow,
} from "../ipc/wire.generated";
import { language, setLanguage } from "../strings";
import {
  deviceText,
  engineOffer,
  placementsDiffer,
  servingRows,
  simpleRows,
} from "./engine-rows";

function row(overrides: Partial<EngineRow>): EngineRow {
  return {
    engine: "strata",
    platform: "windows-x86_64",
    backend: "hip",
    install: "not_installed",
    version: null,
    process: "stopped",
    cpu_fallback: false,
    gpu: "verification_pending",
    refusal: null,
    ...overrides,
  };
}

test("the Engines block lists Strata before vLLM and keeps each engine's backends in snapshot order", () => {
  const rows = [
    row({ engine: "vllm", backend: "rocm" }),
    row({ engine: "strata", backend: "hip" }),
    row({ engine: "llama_server", backend: "cpu" }),
    row({ engine: "strata", backend: "cuda13" }),
    row({ engine: "ollama", backend: "cpu" }),
  ];
  expect(
    servingRows(rows).map(({ engine, backend }) => [engine, backend]),
  ).toEqual([
    ["strata", "hip"],
    ["strata", "cuda13"],
    ["vllm", "rocm"],
  ]);
  expect(simpleRows(rows).map(({ engine }) => engine)).toEqual([
    "llama_server",
    "ollama",
  ]);
});

test("a pending row keeps its CPU path or offers the GPU when the build needs it", () => {
  const pending = row({ engine: "vllm", backend: "rocm", cpu_fallback: true });
  expect(engineOffer(pending).install).toBe("cpu");
  expect(engineOffer({ ...pending, install: "installed" }).run).toBe("cpu");
  const noCpu = row({ engine: "strata", backend: "hip" });
  expect(engineOffer(noCpu).install).toBe("accelerated");
  expect(engineOffer({ ...noCpu, install: "installed" }).run).toBe(
    "accelerated",
  );
  for (const install of ["not_installed", "installed"] as const) {
    const noBuild = row({ backend: null, gpu: "none", install });
    expect(engineOffer(noBuild).install).toBeNull();
    expect(engineOffer(noBuild).run).toBeNull();
  }
  const verified = row({ gpu: "verified", install: "installed" });
  expect(engineOffer(verified).run).toBe("accelerated");
  expect(engineOffer({ ...verified, install: "not_installed" }).install).toBe(
    "accelerated",
  );
});

test("a refused row offers no command at all", () => {
  const ready = { gpu: "verified", cpu_fallback: true } as const;
  // Without the refusal, each row offers the command beside it.
  const offered = [
    [row({ ...ready, install: "installed" }), "run"],
    [row(ready), "install"],
    [
      row({
        ...ready,
        install: "installing",
        progress: {
          phase: "downloading",
          downloaded_bytes: 1_200_000_000,
          total_bytes: 4_800_000_000,
          failure: null,
        },
      }),
      "cancel",
    ],
    [row({ ...ready, install: "installed", process: "running" }), "stop"],
  ] as const;
  for (const [each, command] of offered) {
    expect(engineOffer(each)[command]).toBeTruthy();
    for (const code of ["no_adapter", "no_package", "kfd_access"] as const) {
      expect(engineOffer({ ...each, refusal: { code } })).toEqual({
        install: null,
        cancel: false,
        run: null,
        stop: false,
      });
    }
  }
});

test("a refused placement keeps the run on the card away and leaves the CPU path", () => {
  const refused = row({
    engine: "vllm",
    backend: "rocm",
    gpu: "verified",
    install: "installed",
    placement: {
      requested: { devices: ["pci:0000:03:00.0"], tensor_parallel: 2 },
      effective: null,
      refusal: { code: "device_count" },
    },
  });
  expect(engineOffer(refused).run).toBeNull();
  expect(engineOffer({ ...refused, cpu_fallback: true }).run).toBe("cpu");
});

test("a row last started on the CPU runs on the CPU again, even when verified on the card", () => {
  const saved = row({
    engine: "vllm",
    backend: "rocm",
    gpu: "verified",
    cpu_fallback: true,
    install: "installed",
    placement: {
      requested: { devices: [], tensor_parallel: null },
      effective: null,
      refusal: null,
    },
  });
  expect(engineOffer(saved).run).toBe("cpu");
  expect(
    engineOffer({
      ...saved,
      placement: {
        requested: { devices: ["pci:0000:03:00.0"], tensor_parallel: 1 },
        effective: null,
        refusal: null,
      },
    }).run,
  ).toBe("accelerated");
});

test("requested and effective placements differ only when their devices or ranks differ", () => {
  const two = {
    devices: ["pci:0000:03:00.0", "pci:0000:04:00.0"],
    tensor_parallel: 2,
  };
  const one = { devices: ["pci:0000:03:00.0"], tensor_parallel: 1 };
  expect(
    placementsDiffer({ requested: two, effective: one, refusal: null }),
  ).toBe(true);
  expect(
    placementsDiffer({ requested: two, effective: { ...two }, refusal: null }),
  ).toBe(false);
  expect(
    placementsDiffer({ requested: two, effective: null, refusal: null }),
  ).toBe(false);
  expect(placementsDiffer(undefined)).toBe(false);
});

/** Solid applies a language write at its next flush. */
function useEnglish() {
  setLanguage("en");
  flush();
}

const before = language();
afterEach(() => {
  setLanguage(before);
  flush();
});

function device(overrides: Partial<Device>): Device {
  return {
    id: "pci:0000:03:00.0",
    backends: ["hip"],
    name: "AMD Radeon RX 7900 XTX",
    total_bytes: 24 * 1024 ** 3,
    available_bytes: 20 * 1024 ** 3,
    unified: false,
    ...overrides,
  };
}

test("a card with a total reading shows its name and its memory", () => {
  useEnglish();
  expect(deviceText([device({})])).toBe("AMD Radeon RX 7900 XTX · 24\u00a0GB");
});

test("a card without a total reading shows its name alone", () => {
  useEnglish();
  expect(deviceText([device({ total_bytes: 0, available_bytes: null })])).toBe(
    "AMD Radeon RX 7900 XTX",
  );
});

test("identical cards are counted once with their shared memory", () => {
  useEnglish();
  expect(deviceText([device({}), device({ id: "pci:0000:04:00.0" })])).toBe(
    "2 × AMD Radeon RX 7900 XTX · 24\u00a0GB",
  );
});
