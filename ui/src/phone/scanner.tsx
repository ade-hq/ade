import { onCleanup } from "solid-js";

type BarcodeDetectorConstructor = {
  new (options: { formats: string[] }): {
    detect(video: HTMLVideoElement): Promise<{ rawValue: string }[]>;
  };
  getSupportedFormats(): Promise<string[]>;
};

async function decoder(
  video: HTMLVideoElement,
): Promise<() => Promise<string | undefined>> {
  const { BarcodeDetector } = globalThis as typeof globalThis & {
    BarcodeDetector?: BarcodeDetectorConstructor;
  };
  if (
    BarcodeDetector &&
    (await BarcodeDetector.getSupportedFormats()).includes("qr_code")
  ) {
    const detector = new BarcodeDetector({ formats: ["qr_code"] });
    return async () => (await detector.detect(video))[0]?.rawValue;
  }

  const { default: jsQR } = await import("jsqr");
  const canvas = document.createElement("canvas");
  const context = canvas.getContext("2d", { willReadFrequently: true });
  if (!context) throw new Error("Camera image is unavailable");
  return async () => {
    const scale = Math.min(
      1,
      720 / Math.max(video.videoWidth, video.videoHeight),
    );
    const width = Math.round(video.videoWidth * scale);
    const height = Math.round(video.videoHeight * scale);
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
    context.drawImage(video, 0, 0, width, height);
    const { data } = context.getImageData(0, 0, width, height);
    return jsQR(data, width, height)?.data;
  };
}

export function Scanner(props: {
  label: string;
  found(value: string): void;
  failed(): void;
}) {
  let stopped = false;
  let stream: MediaStream | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;

  onCleanup(() => {
    stopped = true;
    clearTimeout(timer);
    stream?.getTracks().forEach((track) => track.stop());
  });

  function useVideo(video: HTMLVideoElement) {
    async function start() {
      const camera = await navigator.mediaDevices.getUserMedia({
        video: { facingMode: { ideal: "environment" } },
        audio: false,
      });
      if (stopped) {
        camera.getTracks().forEach((track) => track.stop());
        return;
      }
      stream = camera;
      video.srcObject = stream;
      await video.play();
      const decode = await decoder(video);
      async function scan() {
        if (stopped) return;
        try {
          const result = video.videoWidth > 0 ? await decode() : undefined;
          if (stopped) return;
          if (result) props.found(result);
          else timer = setTimeout(() => void scan(), 150);
        } catch {
          if (!stopped) props.failed();
        }
      }
      await scan();
    }
    void start().catch(() => {
      if (!stopped) props.failed();
    });
  }

  return (
    <video
      ref={useVideo}
      class="phone-camera"
      aria-label={props.label}
      muted
      playsinline
    />
  );
}
