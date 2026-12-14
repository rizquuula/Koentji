// The wasm bridge passes snapshots as JSON strings. Defer drawing until
// Leptos has mounted the canvases for the current report.
const analyticsCharts = new Map();
const analyticsTimers = new Map();
const analyticsCount = new Intl.NumberFormat('en');
const denialPalette = [
    'RateLimitExceeded', 'Expired', 'FreeTrialEnded', 'Revoked', 'UnknownKey', 'BackendError',
];
let lastAnalyticsData;
let lastUsageData;

function queueAnalyticsRender(key, render) {
    clearTimeout(analyticsTimers.get(key));
    analyticsTimers.set(key, setTimeout(function () {
        analyticsTimers.delete(key);
        const view = document.querySelector('.analytics-view');
        if (view && typeof Chart !== 'undefined') render(getComputedStyle(view));
    }, 0));
}

function readAnalyticsData(dataJson) {
    try {
        return JSON.parse(dataJson);
    } catch (_) {
        return null;
    }
}

function clearAnalyticsCharts() {
    analyticsTimers.forEach(timer => clearTimeout(timer));
    analyticsTimers.clear();
    analyticsCharts.forEach(chart => chart.destroy());
    analyticsCharts.clear();
    lastAnalyticsData = null;
    lastUsageData = null;
}

document.addEventListener('koentji-theme', function () {
    if (lastAnalyticsData) {
        queueAnalyticsRender('snapshot', (style) => renderAnalyticsChartsImpl(lastAnalyticsData, style));
    }
    if (lastUsageData) {
        queueAnalyticsRender('usage', (style) => renderUsageChartImpl(lastUsageData, style));
    }
});

function renderUsageChart(dataJson) {
    lastUsageData = readAnalyticsData(dataJson);
    if (lastUsageData) {
        queueAnalyticsRender('usage', (style) => renderUsageChartImpl(lastUsageData, style));
    }
}

function renderAnalyticsCharts(dataJson) {
    lastAnalyticsData = readAnalyticsData(dataJson);
    if (lastAnalyticsData) {
        queueAnalyticsRender('snapshot', (style) => renderAnalyticsChartsImpl(lastAnalyticsData, style));
    }
}

function replaceAnalyticsChart(id, config) {
    const oldChart = analyticsCharts.get(id);
    if (oldChart) oldChart.destroy();
    analyticsCharts.delete(id);

    const canvas = document.getElementById(id);
    if (canvas) analyticsCharts.set(id, new Chart(canvas, config));
}

function analyticsColor(style, token, fallback) {
    return style.getPropertyValue(token).trim() || fallback;
}

function analyticsOptions(style) {
    const ink = analyticsColor(style, '--ink', '#171717');
    const muted = analyticsColor(style, '--muted', '#525252');
    const line = analyticsColor(style, '--line', '#e5e5e5');
    const panel = analyticsColor(style, '--panel', '#ffffff');

    return {
        responsive: true,
        maintainAspectRatio: false,
        animation: false,
        color: muted,
        font: { family: style.fontFamily, size: 11 },
        plugins: {
            legend: {
                position: 'bottom',
                labels: {
                    color: muted,
                    boxWidth: 8,
                    boxHeight: 8,
                    usePointStyle: true,
                    pointStyle: 'rect',
                    padding: 10,
                },
            },
            tooltip: {
                backgroundColor: panel,
                borderColor: line,
                borderWidth: 1,
                titleColor: ink,
                bodyColor: ink,
                padding: 10,
            },
        },
    };
}

function analyticsLineOptions(style, stacked = false) {
    const options = analyticsOptions(style);
    const line = analyticsColor(style, '--line', '#e5e5e5');

    Object.assign(options.plugins.legend.labels, {
        pointStyle: 'line',
        pointStyleWidth: 20,
        generateLabels(chart) {
            return Chart.defaults.plugins.legend.labels.generateLabels(chart).map(label => {
                // Point-style legends otherwise read the point's style, which has no line dash.
                const dataset = chart.data.datasets[label.datasetIndex];
                const count = stacked ? dataset.data.reduce((sum, value) => sum + value, 0) : 0;
                return {
                    ...label,
                    text: stacked ? `${label.text} · ${analyticsCount.format(count)}` : label.text,
                    lineWidth: dataset.borderWidth,
                    lineDash: dataset.borderDash,
                    strokeStyle: dataset.borderColor,
                };
            });
        },
    });

    options.interaction = { mode: 'index', intersect: false };
    options.scales = {
        x: {
            grid: { display: false },
            border: { color: line },
            ticks: {
                color: options.color,
                maxRotation: 0,
                autoSkip: true,
                maxTicksLimit: 8,
            },
        },
        y: {
            beginAtZero: true,
            stacked: stacked,
            grid: { color: line },
            border: { display: false },
            ticks: { color: options.color, maxTicksLimit: 5 },
        },
    };

    return options;
}

// Render bucket labels in the browser's timezone. Coarser buckets show
// dates, with time reserved for sub-daily buckets.
function formatTrafficLabels(tsList, rangeIs24h, bucketSecs) {
    if (!Array.isArray(tsList)) return [];
    const time = new Intl.DateTimeFormat('en', { hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
    const day = new Intl.DateTimeFormat('en-GB', { day: '2-digit', month: 'short' });
    const dailyOrCoarser = bucketSecs >= 86400;

    return tsList.map(function (ms) {
        if (dailyOrCoarser) return day.format(ms);
        if (rangeIs24h) return time.format(ms);
        return day.format(ms) + ' ' + time.format(ms);
    });
}

function analyticsDataset(label, data, color, { fill = false, borderDash = [] } = {}) {
    return {
        label: label,
        data: data,
        borderColor: color,
        backgroundColor: fill ? color + '24' : color,
        borderWidth: 2,
        borderDash,
        fill: fill,
        pointBackgroundColor: color,
        pointBorderColor: color,
        pointRadius: 0,
        pointHoverRadius: 3,
        spanGaps: false,
    };
}

function renderUsageChartImpl(data, style) {
    const labels = formatTrafficLabels(data.ts, data.rangeIs24h, data.bucketSecs);
    const color = analyticsColor(style, '--analytics-usage', '#171717');

    replaceAnalyticsChart('usage-chart', {
        type: 'line',
        data: { labels, datasets: [analyticsDataset('Usage consumed', data.usage, color, { fill: true })] },
        options: analyticsLineOptions(style),
    });
}

function renderAnalyticsChartsImpl(data, style) {
    const labels = formatTrafficLabels(data.trafficTs, data.rangeIs24h, data.bucketSecs);
    const allowed = analyticsColor(style, '--analytics-allowed', '#171717');
    const denied = analyticsColor(style, '--analytics-denied', '#737373');
    const p50 = analyticsColor(style, '--analytics-p50', '#171717');
    const p95 = analyticsColor(style, '--analytics-p95', '#525252');
    const p99 = analyticsColor(style, '--analytics-p99', '#737373');

    replaceAnalyticsChart('traffic-chart', {
        type: 'line',
        data: {
            labels: labels,
            datasets: [
                analyticsDataset('Allowed', data.trafficAllowed, allowed, { fill: true }),
                analyticsDataset('Denied', data.trafficDenied, denied, { fill: '-1', borderDash: [6, 4] }),
            ],
        },
        options: analyticsLineOptions(style, true),
    });

    // Show isolated latency samples while preserving gaps between them.
    const latencyDatasets = [
        analyticsDataset('p50', data.latencyP50, p50),
        analyticsDataset('p95', data.latencyP95, p95, { borderDash: [6, 4] }),
        analyticsDataset('p99', data.latencyP99, p99, { borderDash: [2, 3] }),
    ];
    latencyDatasets.forEach(dataset => {
        dataset.pointRadius = ({ dataIndex }) => {
            const isolated = dataset.data[dataIndex - 1] == null && dataset.data[dataIndex + 1] == null;
            return isolated ? 2 : 0;
        };
    });
    replaceAnalyticsChart('latency-chart', {
        type: 'line',
        data: { labels, datasets: latencyDatasets },
        options: analyticsLineOptions(style),
    });

    const reasonLabels = data.denialLabels.map(function (reason) {
        const label = reason.replace(/([a-z])([A-Z])/g, '$1 $2').replace(/_/g, ' ').toLowerCase();
        return label.charAt(0).toUpperCase() + label.slice(1);
    });
    const reasonOptions = analyticsOptions(style);
    reasonOptions.cutout = '68%';
    reasonOptions.plugins.legend.labels.generateLabels = function (chart) {
        const generate = Chart.overrides.doughnut.plugins.legend.labels.generateLabels;
        return generate(chart).map(function (label) {
            return { ...label, text: `${label.text} · ${analyticsCount.format(data.denialCounts[label.index])}` };
        });
    };
    const reasonColors = data.denialLabels.map(reason => {
        const index = denialPalette.indexOf(reason);
        return analyticsColor(style, `--chart-color-${index === -1 ? 7 : index + 1}`, '#737373');
    });

    replaceAnalyticsChart('denials-chart', {
        type: 'doughnut',
        data: {
            labels: reasonLabels,
            datasets: [
                {
                    data: data.denialCounts,
                    backgroundColor: reasonColors,
                    borderColor: analyticsColor(style, '--panel', '#ffffff'),
                    borderWidth: 2,
                },
            ],
        },
        options: reasonOptions,
    });
    const denials = document.getElementById('denials-chart');
    if (denials) {
        const breakdown = reasonLabels.map((label, index) => `${label} ${analyticsCount.format(data.denialCounts[index])}`);
        denials.setAttribute('aria-label', 'Denied requests by reason. ' + breakdown.join(', '));
    }
}
