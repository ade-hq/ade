// Decode the preview from the selected bytes. iOS can supply a converted JPEG from its picker.
const PHONE_PHOTO_EDGE = 2048;

export function photoFile(file: File): boolean {
  return (
    file.type.startsWith("image/") ||
    /\.(?:png|jpe?g|gif|webp|heic|heif|avif|tiff?|bmp)$/iu.test(file.name)
  );
}

/** A photo this page converts to JPEG before its size counts. */
export function heicPhoto(file: File): boolean {
  return (
    /(?:heic|heif)/iu.test(file.type) || /\.(?:heic|heif)$/iu.test(file.name)
  );
}

export async function preparePhoto(file: File, phone: boolean): Promise<File> {
  if (!photoFile(file)) return file;
  const heic = heicPhoto(file);
  const original = URL.createObjectURL(file);
  try {
    const image = new Image();
    image.src = original;
    try {
      await image.decode();
    } catch (error) {
      if (heic) throw error;
      // A browser without this decoder can still upload the original as a file.
      return file;
    }
    const scale = phone
      ? Math.min(
          1,
          PHONE_PHOTO_EDGE / Math.max(image.naturalWidth, image.naturalHeight),
        )
      : 1;
    if (!heic && scale === 1 && (!phone || file.size <= 10 * 1024 * 1024))
      return file;
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(image.naturalWidth * scale));
    canvas.height = Math.max(1, Math.round(image.naturalHeight * scale));
    const context = canvas.getContext("2d");
    if (!context) throw new Error("The photo decoder is unavailable");
    context.fillStyle = "white";
    context.fillRect(0, 0, canvas.width, canvas.height);
    context.drawImage(image, 0, 0, canvas.width, canvas.height);
    const blob = await new Promise<Blob | null>((resolve) =>
      canvas.toBlob(resolve, "image/jpeg", 0.88),
    );
    if (!blob || blob.type !== "image/jpeg")
      throw new Error("Could not convert the photo");
    return new File([blob], file.name.replace(/(?:\.[^.]+)?$/u, ".jpg"), {
      type: "image/jpeg",
    });
  } finally {
    URL.revokeObjectURL(original);
  }
}
