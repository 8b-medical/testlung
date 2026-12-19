import { useEffect, useRef, useState } from 'react';
import { Card, Flex, Group, Text, useComputedColorScheme } from '@mantine/core';
import uPlot from 'uplot';
import { Unit } from './Unit';
import 'uplot/dist/uPlot.min.css';

/** The last few seconds of samples, shared by the charts. Mutated in place. */
export interface History {
  version: number;
  t: number[];
  series: Record<string, number[]>;
}

export const WINDOW_S = 10;

export function newHistory(keys: string[]): History {
  return { version: 0, t: [], series: Object.fromEntries(keys.map(k => [k, []])) };
}

export function clearHistory(h: History) {
  h.t.length = 0;
  for (const arr of Object.values(h.series)) arr.length = 0;
  h.version++;
}

export function pushHistory(h: History, t: number, values: Record<string, number>) {
  // Time restarts at 0 on every connection.
  if (h.t.length > 0 && t < h.t[h.t.length - 1]) clearHistory(h);
  h.t.push(t);
  for (const [k, arr] of Object.entries(h.series)) arr.push(values[k]);
  // Keep a little more than the window so the left edge never shows a gap.
  const cut = h.t.findIndex(x => x >= t - WINDOW_S - 0.5);
  if (cut > 0) {
    h.t.splice(0, cut);
    for (const arr of Object.values(h.series)) arr.splice(0, cut);
  }
  h.version++;
}

export interface Line {
  key: string;
  label: string;
  /** Light and dark steps of the same categorical slot. */
  color: [string, string];
}

export function Swatch({ line }: { line: Line }) {
  return (
    <span
      aria-hidden
      style={{
        display: 'inline-block',
        width: 10,
        height: 10,
        borderRadius: 2,
        flex: 'none',
        background: `light-dark(${line.color[0]}, ${line.color[1]})`,
      }}
    />
  );
}

const INK = { light: { axis: '#666666', grid: '#e7e7e7' }, dark: { axis: '#9c9c9c', grid: '#404040' } };

/**
 * A card with a rolling line chart of `lines` from `history`, one unit on one axis. The
 * header names each line; hovering shows the values under the cursor there.
 */
export function Chart(props: {
  title: string;
  history: History;
  lines: Line[];
  unit: string;
  digits: number;
  height: number;
  empty: string | null;
}) {
  const { title, history, lines, unit, digits, height, empty } = props;
  const box = useRef<HTMLDivElement>(null);
  const scheme = useComputedColorScheme('light');
  const [hover, setHover] = useState<{ t: number; values: (number | null)[] } | null>(null);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const dark = scheme === 'dark';
    const ink = dark ? INK.dark : INK.light;
    const axis = { stroke: ink.axis, grid: { stroke: ink.grid, width: 1 }, ticks: { stroke: ink.grid, width: 1 } };
    const plot = new uPlot(
      {
        width: el.clientWidth,
        height,
        legend: { show: false },
        cursor: { drag: { x: false, y: false } },
        scales: { x: { time: false } },
        axes: [
          { ...axis, label: 'Seconds', incrs: [1, 2, 5, 10] },
          { ...axis, label: unit, size: 56 },
        ],
        series: [
          {},
          ...lines.map(l => ({ stroke: dark ? l.color[1] : l.color[0], width: 2, points: { show: false } })),
        ],
        hooks: {
          setCursor: [
            u => {
              const i = u.cursor.idx;
              setHover(
                i == null || u.data[0][i] == null
                  ? null
                  : { t: u.data[0][i], values: lines.map((_, k) => u.data[k + 1][i] ?? null) },
              );
            },
          ],
        },
      },
      [[], ...lines.map(() => [])],
      el,
    );

    let seen = -1;
    let frame = requestAnimationFrame(function draw() {
      if (history.version !== seen) {
        seen = history.version;
        const end = history.t.at(-1) ?? WINDOW_S;
        plot.batch(() => {
          plot.setData([history.t, ...lines.map(l => history.series[l.key])] as uPlot.AlignedData);
          plot.setScale('x', { min: Math.max(0, end - WINDOW_S), max: Math.max(WINDOW_S, end) });
        });
      }
      frame = requestAnimationFrame(draw);
    });
    const resize = new ResizeObserver(() => plot.setSize({ width: el.clientWidth, height }));
    resize.observe(el);
    return () => {
      cancelAnimationFrame(frame);
      resize.disconnect();
      plot.destroy();
    };
  }, [history, lines, unit, height, scheme]);

  return (
    <Card withBorder padding="sm">
      {/* Two rows on a phone, hovering or not, so the chart doesn't move under a finger. */}
      <Flex justify="space-between" mb={4} direction={{ base: 'column', sm: 'row' }}>
        <Group gap="sm" wrap="nowrap">
          <Text fw={500} size="sm">
            {title}
          </Text>
          {hover && (
            <Text size="sm" c="dimmed" style={{ fontVariantNumeric: 'tabular-nums' }}>
              {hover.t.toFixed(2)} <Unit size="0.85em">s</Unit>
            </Text>
          )}
        </Group>
        <Group gap="sm">
          {lines.map((l, k) => (
            <Group key={l.key} gap={6} wrap="nowrap">
              <Swatch line={l} />
              <Text size="sm" style={{ fontVariantNumeric: 'tabular-nums' }}>
                {l.label}
                {hover && (
                  <>
                    : {hover.values[k]?.toFixed(digits) ?? '–'} <Unit size="0.85em">{unit}</Unit>
                  </>
                )}
              </Text>
            </Group>
          ))}
        </Group>
      </Flex>
      <div style={{ position: 'relative' }}>
        <div ref={box} style={{ width: '100%' }} />
        {empty && (
          <Text
            c="dimmed"
            size="sm"
            style={{ position: 'absolute', inset: 0, display: 'grid', placeItems: 'center', pointerEvents: 'none' }}
          >
            {empty}
          </Text>
        )}
      </div>
    </Card>
  );
}
