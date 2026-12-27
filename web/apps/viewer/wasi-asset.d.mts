export function prepareWasiAsset(path?: URL): {
  fileName: string;
  gzip(): Uint8Array;
} | null;
