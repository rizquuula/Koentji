import init from './koentji.js';

const loading = document.getElementById('loading');
try {
  await init();
  loading.remove();
} catch (error) {
  loading.textContent = 'Could not load the preview. Run make mock-build and refresh this page.';
  console.error(error);
}
