import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig, loadEnv, type ProxyOptions } from 'vite';
import { normalizeBasePath } from './base-path.mjs';
import { pdfiumNotices, prepareWasiAsset } from './wasi-asset.mjs';

export default defineConfig(({ mode, command, isSsrBuild }) => {
	const env = loadEnv(mode, '.', '');
	const latexdDevOrigin = env.LATEXD_DEV_ORIGIN || 'http://127.0.0.1:4380';
	const viewerBasePath = normalizeBasePath(env.LATEXD_VIEWER_BASE_PATH);
	const proxy: Record<string, string | ProxyOptions> = {
		'/api': latexdDevOrigin,
		'/artifacts': latexdDevOrigin,
		'/ws': {
			target: latexdDevOrigin,
			ws: true
		}
	};

	if (viewerBasePath) {
		proxy[`${viewerBasePath}/api`] = latexdDevOrigin;
		proxy[`${viewerBasePath}/artifacts`] = latexdDevOrigin;
		proxy[`${viewerBasePath}/ws`] = {
			target: latexdDevOrigin,
			ws: true
		};
	}

	const asset = command === 'build' && prepareWasiAsset();
	return {
		define: { 'import.meta.env.LATEXD_WASI_GZIP': JSON.stringify(asset ? asset.fileName : '') },
		worker: { format: 'es' },
		plugins: [sveltekit(), command === 'build' && !isSsrBuild && {
			name: 'latexd-pdfium-notices',
			generateBundle() {
				for (const notice of pdfiumNotices()) {
					this.emitFile({ type: 'asset', ...notice });
				}
			}
		}, asset && !isSsrBuild && {
			name: 'latexd-wasi-gzip',
			generateBundle() {
				this.emitFile({ type: 'asset', fileName: asset.fileName, source: asset.gzip() });
			}
		}],
		server: {
			proxy,
			allowedHosts: true
		}
	};
});
