export function prepareWasiAsset(path?: URL): {
  fileName: string;
  gzip(): Uint8Array;
} | null;
export function pdfiumNotices(): Array<{ fileName: string; source: Uint8Array }>;
