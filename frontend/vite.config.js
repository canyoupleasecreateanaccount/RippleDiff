import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// One IIFE script and one stylesheet, inlined by the CLI into report.html.
export default defineConfig({
  plugins: [react()],
  define: { 'process.env.NODE_ENV': JSON.stringify('production') },
  build: {
    outDir: '../assets/report',
    emptyOutDir: false,
    cssCodeSplit: false,
    sourcemap: false,
    minify: true,
    lib: {
      entry: 'src/main.jsx',
      name: 'RippleDiffReport',
      formats: ['iife'],
      fileName: () => 'app.js',
      cssFileName: 'app',
    },
  },
});
