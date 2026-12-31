import { expect, it } from 'vitest';
import { readJpegStream } from './jpeg-stream';

it('reads split headers and frames and keeps the newest frame per read', async () => {
  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(Uint8Array.of(0, 0));
      controller.enqueue(Uint8Array.of(0, 2, 1));
      controller.enqueue(Uint8Array.of(2, 0, 0, 0, 1, 3));
      controller.enqueue(Uint8Array.of(0, 0, 0, 0));
      controller.close();
    },
  });
  const received: (number[] | undefined)[] = [];
  await readJpegStream(stream, (frame) => received.push(frame && [...frame]));
  expect(received).toEqual([[3], undefined]);
});
