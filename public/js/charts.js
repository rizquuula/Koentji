// The dashboard passes chart series as JSON over the wasm-bindgen bridge.
const dashboardCharts = new Map();
const dayMs = 86_400_000;
const chartDay = new Intl.DateTimeFormat('en-US', {
    timeZone: 'UTC', month: 'short', day: 'numeric'
});
const chartFullDay = new Intl.DateTimeFormat('en-US', {
    timeZone: 'UTC', year: 'numeric', month: 'short', day: 'numeric'
});

function renderDashboardChart(id, dataJson) {
    destroyDashboardChart(id);
    if (typeof Chart !== 'function') return;

    const state = { rows: JSON.parse(dataJson), chart: null, frame: null };
    state.frame = requestAnimationFrame(() => {
        state.frame = null;
        const canvas = document.getElementById(id);
        if (canvas) drawDashboardChart(canvas, state);
    });
    dashboardCharts.set(id, state);
}

function destroyDashboardChart(id) {
    const state = dashboardCharts.get(id);
    if (!state) return;

    cancelAnimationFrame(state.frame);
    state.chart?.canvas?.parentElement?.classList.remove('dashboard-plot-ready');
    state.chart?.destroy();
    dashboardCharts.delete(id);
}

document.addEventListener('koentji-theme', () => {
    for (const state of dashboardCharts.values()) {
        if (state.chart?.canvas.isConnected) {
            const canvas = state.chart.canvas;
            state.chart.destroy();
            drawDashboardChart(canvas, state);
        }
    }
});

function drawDashboardChart(canvas, state) {
    const styles = getComputedStyle(canvas);
    const color = (token) => styles.getPropertyValue(token).trim();
    const colors = {
        ink: color('--ink'),
        muted: color('--muted'),
        line: color('--line'),
        panel: color('--panel'),
        palette: Array.from({ length: 8 }, (_, i) => color(`--chart-color-${i + 1}`)),
        usage: Array.from({ length: 4 }, (_, i) => color(`--chart-usage-${i + 1}`)),
    };
    const dataset = dashboardConfig(canvas.id, state.rows, colors);
    const { plugins, ...extraOptions } = dataset.options;
    canvas.parentElement.classList.add('dashboard-plot-ready');
    state.chart = new Chart(canvas, {
        type: dataset.type,
        data: dataset.data,
        options: {
            responsive: true,
            maintainAspectRatio: false,
            animation: false,
            color: colors.muted,
            font: { family: styles.fontFamily, size: 11 },
            plugins: {
                legend: { display: false },
                ...plugins,
                tooltip: {
                    backgroundColor: colors.panel,
                    titleColor: colors.ink,
                    bodyColor: colors.ink,
                    borderColor: colors.line,
                    borderWidth: 1,
                    padding: 10,
                    ...plugins?.tooltip,
                },
            },
            ...extraOptions,
        }
    });
}

function dashboardConfig(id, rows, colors) {
    const countAxis = {
        beginAtZero: true,
        border: { display: false, dash: [3, 4] },
        grid: { color: colors.line, drawTicks: false },
        ticks: { color: colors.muted, precision: 0, maxTicksLimit: 5, padding: 9 },
    };
    const timeAxis = {
        border: { display: false },
        grid: { display: false },
        ticks: { color: colors.muted, maxTicksLimit: 6, padding: 7 },
    };

    if (id === 'trend-chart') {
        const points = [];
        for (const [date, count] of rows) {
            const day = Date.parse(`${date}T00:00:00Z`) / dayMs;
            if (!Number.isFinite(day)) continue;

            // Put zeros at both ends of a gap so calendar time and the flat
            // stretch without issuance remain visible without filling long gaps.
            const lastDay = points.at(-1)?.x;
            if (lastDay != null && day - lastDay > 1) {
                points.push({ x: lastDay + 1, y: 0 });
                if (day - lastDay > 2) points.push({ x: day - 1, y: 0 });
            }
            points.push({ x: day, y: count });
        }

        return {
            type: 'line',
            data: {
                datasets: [{
                    label: 'Keys created',
                    data: points,
                    borderColor: colors.palette[0],
                    backgroundColor: ({ chart }) => {
                        const area = chart.chartArea;
                        if (!area) return 'transparent';
                        const fill = chart.ctx.createLinearGradient(0, area.top, 0, area.bottom);
                        fill.addColorStop(0, colors.palette[0] + '45');
                        fill.addColorStop(1, colors.palette[0] + '03');
                        return fill;
                    },
                    borderWidth: 2,
                    pointRadius: points.length > 10 ? 0 : 3,
                    pointHoverRadius: 5,
                    pointHitRadius: 12,
                    pointBackgroundColor: colors.palette[0],
                    fill: true,
                }]
            },
            options: {
                interaction: { mode: 'nearest', intersect: false, axis: 'x' },
                scales: {
                    x: {
                        ...timeAxis,
                        type: 'linear',
                        bounds: 'data',
                        ticks: {
                            ...timeAxis.ticks,
                            precision: 0,
                            callback: (value) => chartDay.format(value * dayMs),
                        },
                    },
                    y: countAxis,
                },
                plugins: {
                    tooltip: { callbacks: { title: ([item]) => chartFullDay.format(item.parsed.x * dayMs) } },
                },
            },
        };
    }

    if (id === 'subscription-chart') {
        return {
            type: 'doughnut',
            data: {
                labels: rows.map(([label]) => label),
                datasets: [{
                    data: rows.map(([, count]) => count),
                    backgroundColor: rows.map((_, i) => colors.palette[i % colors.palette.length]),
                    borderColor: colors.panel,
                    borderWidth: 2,
                    hoverOffset: 3,
                }],
            },
            options: {
                cutout: '69%',
                plugins: {
                    legend: {
                        position: 'bottom',
                        labels: {
                            color: colors.muted,
                            usePointStyle: true,
                            pointStyle: 'rect',
                            boxWidth: 8,
                            boxHeight: 8,
                            padding: 10,
                        },
                    },
                },
            },
        };
    }

    const buckets = ['0-25%', '25-50%', '50-75%', '75-100%'];
    const values = new Map(rows);
    return {
        type: 'bar',
        data: {
            labels: buckets.map((bucket) => bucket.replace('-', '–')),
            datasets: [{
                label: 'Keys',
                data: buckets.map((bucket) => values.get(bucket) ?? 0),
                backgroundColor: colors.usage,
                borderRadius: 5,
                maxBarThickness: 52,
            }],
        },
        options: { scales: { x: timeAxis, y: countAxis } },
    };
}
