export const jpegStreamType = 'application/vnd.mirrors.frames';
const maximumFrameBytes = 8 * 1024 * 1024;

export async function readJpegStream(
  body: ReadableStream<Uint8Array>,
  receive: (frame: Uint8Array<ArrayBuffer> | undefined) => void,
) {
  const reader = body.getReader();
  const header = new Uint8Array(4);
  let headerBytes = 0;
  let frame: Uint8Array<ArrayBuffer> | undefined;
  let frameBytes = 0;

  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) return;
      let newest: Uint8Array<ArrayBuffer> | undefined;
      let packetReceived = false;
      let offset = 0;
      while (offset < value.length) {
        if (!frame) {
          const bytes = Math.min(header.length - headerBytes, value.length - offset);
          header.set(value.subarray(offset, offset + bytes), headerBytes);
          offset += bytes;
          headerBytes += bytes;
          if (headerBytes < header.length) continue;
          headerBytes = 0;
          const length = new DataView(header.buffer).getUint32(0);
          if (length > maximumFrameBytes) throw new Error('Invalid JPEG stream frame size');
          if (length === 0) {
            packetReceived = true;
            continue;
          }
          frame = new Uint8Array(length);
          frameBytes = 0;
        }
        const bytes = Math.min(frame.length - frameBytes, value.length - offset);
        frame.set(value.subarray(offset, offset + bytes), frameBytes);
        offset += bytes;
        frameBytes += bytes;
        if (frameBytes === frame.length) {
          newest = frame;
          frame = undefined;
          packetReceived = true;
        }
      }
      if (packetReceived) receive(newest);
    }
  } finally {
    await reader.cancel().catch(() => {});
    reader.releaseLock();
  }
}
