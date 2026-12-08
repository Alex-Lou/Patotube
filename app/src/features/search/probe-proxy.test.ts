import { afterEach, describe, expect, it, vi } from 'vitest';
import { probeProxy } from './use-player-video';

describe('probeProxy', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('surfaces the proxy status and reason on failure', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response('upstream status 403 Forbidden', { status: 502 })));
    expect(await probeProxy('http://patostream.localhost/x.video')).toBe(
      'proxy 502: upstream status 403 Forbidden',
    );
  });

  it('reports the content type when the proxy answers', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response('ab', { status: 206, headers: { 'content-type': 'video/mp4' } })));
    expect(await probeProxy('http://patostream.localhost/x.video')).toBe('proxy 206 video/mp4');
  });

  it('says when the proxy cannot be reached', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => { throw new Error('boom'); }));
    expect(await probeProxy('http://patostream.localhost/x.video')).toBe('proxy unreachable: boom');
  });
});
