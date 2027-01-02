import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import { loadEnv } from 'vite';
import { defineConfig } from 'vitest/config';
import { serverConfig } from './server-config.ts';

/** `carapanan web serve`, which only answers to its own address. */
const api = process.env.CARAPANA_API ?? 'http://127.0.0.1:7979';
const apiProxy = { target: api, changeOrigin: true, headers: { origin: api } };

export default defineConfig(({ mode }) => {
  const env = loadEnv(mode, '.', ['HOST', 'PORT']);
  return {
    plugins: [
      sveltekit({
        adapter: adapter({ fallback: 'index.html' }),
        // Nothing the agents write can run or load anything here.
        csp: {
          mode: 'hash',
          directives: {
            'default-src': ['none'],
            'script-src': ['self'],
            'style-src': ['self', 'unsafe-inline'],
            'img-src': ['self'],
            'media-src': ['self'],
            'font-src': ['self'],
            'connect-src': ['self'],
            'manifest-src': ['self'],
          },
        },
      }),
    ],
    server: { ...serverConfig(env), proxy: { '/api': apiProxy } },
    preview: { ...serverConfig(env, 4173), proxy: { '/api': apiProxy } },
    test: { include: ['src/**/*.test.ts'] },
  };
});
