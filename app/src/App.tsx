import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import {
  Alert,
  Anchor,
  AppShell,
  Badge,
  Button,
  Card,
  Chip,
  CopyButton,
  FileButton,
  Group,
  Loader,
  NumberInput,
  SegmentedControl,
  SimpleGrid,
  Stack,
  Text,
  TextInput,
  Title,
} from '@mantine/core';
import { Api, apiBase, type Connection, type LinkState, type Port, type Sample, type Status } from './api';
import { Chart, Swatch, type Line } from './Chart';
import { History } from './history';
import { Unit } from './Unit';

const COMPLIANCE = [0.01, 0.02, 0.03, 0.04, 0.05, 0.06, 0.07, 0.08, 0.09, 0.1];
const VENT = 'Vent the lung to atmosphere first.';

// Categorical slots 1–3 (light, dark), assigned in order.
const PRESSURE_LINES: Line[] = [
  { key: 'proximal', label: 'Proximal', color: ['#257de0', '#338ced'] },
  { key: 'lung', label: 'Lung', color: ['#f47230', '#e76624'] },
];
const VOLUME_LINES: Line[] = [{ key: 'volume', label: 'Volume', color: ['#00b894', '#00a888'] }];

const STATE_LABEL: Record<LinkState, string> = {
  disconnected: 'Disconnected',
  connecting: 'Connecting',
  zeroing: 'Zeroing',
  streaming: 'Streaming',
  waiting: 'No data',
  error: 'Error',
};
const STATE_COLOR: Record<LinkState, string> = {
  disconnected: 'gray',
  connecting: 'blue',
  zeroing: 'blue',
  streaming: 'green',
  waiting: 'yellow',
  error: 'red',
};

const isLive = (s: Status) => s.state === 'streaming' || s.state === 'zeroing';
const isConnected = (s: Status) => s.state !== 'disconnected' && s.state !== 'error';

export function App() {
  const [api, setApi] = useState<Api | null>(null);
  const [apiError, setApiError] = useState<string | null>(null);
  const [status, setStatus] = useState<Status | null>(null);
  const [online, setOnline] = useState(false);
  // On a phone, the setup cards and the readings take turns.
  const [setup, setSetup] = useState(false);
  const [sample, setSample] = useState<Sample | null>(null);
  const latest = useRef<Sample | null>(null);
  const history = useMemo(() => new History(['proximal', 'lung', 'volume']), []);

  useEffect(() => {
    apiBase()
      .then(base => setApi(new Api(base)))
      .catch(e => setApiError(String(e)));
  }, []);

  useEffect(() => {
    if (!api) return;
    const push = (s: Sample) => {
      if (s.reading) {
        history.push(s.t, {
          proximal: s.reading.proximal_cmh2o,
          lung: s.reading.lung_cmh2o,
          volume: s.volume_ml,
        });
      }
    };
    return api.stream(e => {
      if (e.type === 'status') {
        setStatus(e);
        if (!isLive(e)) latest.current = null;
        if (e.state === 'connecting') history.clear();
        history.running = isConnected(e);
      } else if (e.type === 'history') {
        // After a disconnect there's nothing to send: keep showing the last readings.
        if (e.t === null || e.samples.length === 0) return;
        history.clear();
        e.samples.forEach(push);
        history.arrived(e.t, performance.now() / 1000);
      } else {
        history.arrived(e.t, performance.now() / 1000);
        latest.current = e;
        push(e);
      }
    }, setOnline);
  }, [api, history]);

  // Readouts refresh 10 times a second; the charts draw every animation frame.
  useEffect(() => {
    const id = window.setInterval(() => setSample(latest.current), 100);
    return () => window.clearInterval(id);
  }, []);

  if (apiError) {
    return (
      <Alert color="red" m="md" title="The API didn't start">
        {apiError}
      </Alert>
    );
  }
  if (!api || !status) {
    return (
      <Group justify="center" mt="xl">
        <Loader size="sm" />
        <Text c="dimmed">{api ? `Connecting to ${api.base}` : 'Starting'}</Text>
      </Group>
    );
  }
  const current = isLive(status) ? sample : null;
  const chartEmpty = !isConnected(status)
    ? 'Connect a lung to plot readings.'
    : !status.check_code
      ? 'Enter the check code to plot pressures.'
      : null;

  return (
    <AppShell
      header={{ height: 52 }}
      navbar={{ width: 340, breakpoint: 'sm', collapsed: { mobile: !setup } }}
      padding="md"
    >
      <AppShell.Header px="md">
        <Group h="100%" justify="space-between" wrap="nowrap">
          <Group gap="sm" wrap="nowrap">
            <Title order={4}>testlung</Title>
            <Badge color={online ? STATE_COLOR[status.state] : 'red'} variant="light">
              {online ? STATE_LABEL[status.state] : 'Offline'}
            </Badge>
            {online && status.state === 'streaming' && (
              <Text size="sm" c="dimmed" visibleFrom="sm">
                {status.frame_rate_hz.toFixed(1)} frames/s · {status.bad_frames} bad
              </Text>
            )}
          </Group>
          <Group gap="sm" wrap="nowrap">
            <ApiLink base={api.base} />
            <Button size="compact-sm" variant="light" hiddenFrom="sm" onClick={() => setSetup(s => !s)}>
              {setup ? 'Readings' : 'Setup'}
            </Button>
          </Group>
        </Group>
      </AppShell.Header>

      <AppShell.Navbar p="md" style={{ overflowY: 'auto' }}>
        <Stack gap="md">
          <ConnectionCard api={api} status={status} onConnect={() => setSetup(false)} />
          <LungCard api={api} status={status} />
        </Stack>
      </AppShell.Navbar>

      <AppShell.Main>
        <Stack gap="md">
          {!status.check_code && (
            <Alert color="blue" p="xs">
              <Text size="sm">Enter the lung's check code to convert raw counts to pressures.</Text>
            </Alert>
          )}
          <Readouts status={status} sample={current} />
          <Chart
            title="Pressure"
            history={history}
            lines={PRESSURE_LINES}
            unit="cmH₂O"
            digits={2}
            height={260}
            empty={chartEmpty}
          />
          {status.pvl && (
            <Chart
              title="Volume"
              history={history}
              lines={VOLUME_LINES}
              unit="mL"
              digits={0}
              height={180}
              empty={chartEmpty}
            />
          )}
          <RawCounts status={status} sample={current} />
        </Stack>
      </AppShell.Main>
    </AppShell>
  );
}

function ApiLink({ base }: { base: string }) {
  const url = `${base}/api`;
  return (
    <Group gap={6} wrap="nowrap" visibleFrom="sm">
      <Text size="sm" c="dimmed">
        API
      </Text>
      <Anchor size="sm" href={url} target="_blank" ff="monospace">
        {url}
      </Anchor>
      {/* Browsers only allow copying on HTTPS or this computer's own pages. */}
      {window.isSecureContext && (
        <CopyButton value={url}>
          {({ copied, copy }) => (
            <Button size="compact-xs" variant="subtle" onClick={copy}>
              {copied ? 'Copied' : 'Copy'}
            </Button>
          )}
        </CopyButton>
      )}
    </Group>
  );
}

/** Runs API calls, keeping the last error for display. */
function useAction() {
  const [error, setError] = useState<string | null>(null);
  const run = useCallback(async (f: () => Promise<unknown>) => {
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, []);
  return { error, run };
}

type Kind = Connection['kind'];

const describe = (c: Connection) =>
  c.kind === 'serial' ? c.port : c.kind === 'rfc2217' ? c.address : `${c.destination} port ${c.remote_port}`;

function ConnectionCard({ api, status, onConnect }: { api: Api; status: Status; onConnect: () => void }) {
  const saved = status.connection;
  const fixed = status.connection_fixed;
  const [kind, setKind] = useState<Kind>(saved?.kind ?? 'serial');
  const [destination, setDestination] = useState(saved?.kind === 'ssh' ? saved.destination : '');
  const [remotePort, setRemotePort] = useState<number>(saved?.kind === 'ssh' ? saved.remote_port : 2217);
  const [address, setAddress] = useState(saved?.kind === 'rfc2217' ? saved.address : '');
  const [port, setPort] = useState(saved?.kind === 'serial' ? saved.port : '');
  const [ports, setPorts] = useState<Port[] | null>(null);
  const { error, run } = useAction();

  // Follow the saved connection when it changes (from here or through the API). Keyed on
  // its JSON, so a status update with the same connection doesn't undo edits.
  const savedKey = JSON.stringify(saved);
  useEffect(() => {
    if (!saved) return;
    setKind(saved.kind);
    if (saved.kind === 'ssh') {
      setDestination(saved.destination);
      setRemotePort(saved.remote_port);
    } else if (saved.kind === 'rfc2217') {
      setAddress(saved.address);
    } else {
      setPort(saved.port);
    }
  }, [savedKey]);

  const refreshPorts = useCallback(
    () =>
      run(async () => {
        setPorts(null);
        setPorts(await api.ports());
      }),
    [api, run],
  );
  useEffect(() => {
    if (kind === 'serial' && ports === null && !fixed) void refreshPorts();
    // Only when the serial tab is first shown.
  }, [kind]);

  const chosen: Connection | null =
    kind === 'ssh'
      ? destination.trim()
        ? { kind, destination: destination.trim(), remote_port: remotePort }
        : null
      : kind === 'rfc2217'
        ? address.trim()
          ? { kind, address: address.trim() }
          : null
        : port
          ? { kind, port }
          : null;
  const connection = fixed ? saved : chosen;
  const connected = isConnected(status);
  const same = connected && JSON.stringify(connection) === savedKey;

  return (
    <Card withBorder padding="md">
      <Stack gap="sm">
        <Text fw={600}>Connection</Text>
        {fixed && saved ? (
          <Stack gap={2}>
            <Text size="xs" c="dimmed">
              This server's lung
            </Text>
            <Text size="sm" ff="monospace" style={{ overflowWrap: 'anywhere' }}>
              {describe(saved)}
            </Text>
          </Stack>
        ) : (
          <SegmentedControl
            size="xs"
            value={kind}
            onChange={v => setKind(v as Kind)}
            data={[
              { value: 'serial', label: 'Serial port' },
              { value: 'rfc2217', label: 'RFC 2217' },
              { value: 'ssh', label: 'SSH' },
            ]}
          />
        )}
        {!fixed && kind === 'serial' && (
          <Stack gap={6}>
            <Group justify="space-between">
              <Text size="sm">Port</Text>
              <Button size="compact-xs" variant="subtle" onClick={() => void refreshPorts()}>
                Refresh
              </Button>
            </Group>
            {ports === null && (
              <Text size="sm" c="dimmed">
                Checking serial ports…
              </Text>
            )}
            {ports?.length === 0 && (
              <Text size="sm" c="dimmed">
                No serial ports found.
              </Text>
            )}
            <Chip.Group value={port} onChange={v => setPort(v as string)}>
              <Group gap={6}>
                {ports?.map(p => (
                  <Chip key={p.name} value={p.name} size="xs">
                    {p.description ? `${p.name} · ${p.description}` : p.name}
                  </Chip>
                ))}
              </Group>
            </Chip.Group>
          </Stack>
        )}
        {!fixed && kind === 'rfc2217' && (
          <TextInput
            label="Server"
            description="Serial-over-network (RFC 2217) server such as ser2net, as host:port"
            placeholder="192.168.1.20:2217"
            value={address}
            onChange={e => setAddress(e.currentTarget.value)}
          />
        )}
        {!fixed && kind === 'ssh' && (
          <>
            <TextInput
              label="SSH destination"
              description="Uses your SSH keys (no password prompt) to reach an RFC 2217 server on that machine's loopback."
              placeholder="pi@bench-pi"
              value={destination}
              onChange={e => setDestination(e.currentTarget.value)}
            />
            <NumberInput
              label="Server port"
              description="On that machine; ser2net's usual port is 2217"
              min={1}
              max={65535}
              value={remotePort}
              onChange={v => setRemotePort(typeof v === 'number' ? v : 2217)}
            />
          </>
        )}
        <Group grow>
          <Button
            variant={same ? 'default' : 'filled'}
            loading={status.state === 'connecting'}
            disabled={!connection}
            onClick={() =>
              connection &&
              void run(async () => {
                await api.connect(connection);
                onConnect();
              })
            }
          >
            {same ? 'Reconnect' : 'Connect'}
          </Button>
          {connected && (
            <Button variant="default" onClick={() => void run(() => api.disconnect())}>
              Disconnect
            </Button>
          )}
        </Group>
        <Text size="xs" c="dimmed">
          Vent the lung to atmosphere before connecting: all channels zero on connect.
        </Text>
        {status.state === 'waiting' && (
          <Alert color="yellow" p="xs">
            <Text size="sm">
              No data from the lung. Check its power, the port, and that the cable is straight-through (not null-modem).
            </Text>
          </Alert>
        )}
        {(error ?? (status.state === 'error' ? status.error : null)) && (
          <Alert color="red" p="xs">
            <Text size="sm">{error ?? status.error}</Text>
          </Alert>
        )}
      </Stack>
    </Card>
  );
}

function LungCard({ api, status }: { api: Api; status: Status }) {
  const [code, setCode] = useState(status.check_code ?? '');
  useEffect(() => setCode(status.check_code ?? ''), [status.check_code]);
  const { error, run } = useAction();
  const dirty = code.trim() !== (status.check_code ?? '');
  const saveCode = (e: FormEvent) => {
    e.preventDefault();
    if (dirty) void run(() => api.update({ check_code: code.trim() || null }));
  };

  return (
    <Card withBorder padding="md">
      <Stack gap="sm">
        <Text fw={600}>Lung</Text>
        <form onSubmit={saveCode}>
          <TextInput
            label="Check code"
            description="Serial number and four channel gains, from the lung's software CD insert"
            placeholder="SL01234 40000 40000 28000 2500"
            value={code}
            onChange={e => setCode(e.currentTarget.value)}
          />
          {dirty && (
            <Group justify="flex-end" mt={6}>
              <Button size="compact-sm" type="submit">
                Save
              </Button>
            </Group>
          )}
        </form>
        <Stack gap={4}>
          <Text size="sm" fw={500}>
            Calibration file
          </Text>
          <Text size="xs" c="dimmed">
            Optional .pvl file from the lung's software CD, needed for volume
          </Text>
          <Group gap="xs">
            <Text size="sm" c={status.pvl ? undefined : 'dimmed'} style={{ flex: 1 }} truncate>
              {status.pvl ?? 'None loaded'}
            </Text>
            <FileButton
              accept=".pvl"
              onChange={file => file && void run(async () => api.setPvl(file.name, await file.text()))}
            >
              {props => (
                <Button size="compact-sm" variant="light" {...props}>
                  {status.pvl ? 'Replace' : 'Load .pvl'}
                </Button>
              )}
            </FileButton>
            {status.pvl && (
              <Button size="compact-sm" variant="subtle" color="gray" onClick={() => void run(() => api.clearPvl())}>
                Remove
              </Button>
            )}
          </Group>
        </Stack>
        <Stack gap={4}>
          <Text size="sm" fw={500}>
            Compliance <Unit>L/cmH₂O</Unit>
          </Text>
          <Text size="xs" c="dimmed">
            As set on the lung's compliance scale (used with the .pvl file for volume)
          </Text>
          <Chip.Group
            value={status.compliance.toFixed(2)}
            onChange={v => void run(() => api.update({ compliance: Number(v) }))}
          >
            <SimpleGrid cols={5} spacing={4} verticalSpacing={4}>
              {COMPLIANCE.map(c => (
                <Chip key={c} value={c.toFixed(2)} size="xs" icon={null} styles={{ label: { paddingInline: 8 } }}>
                  {c.toFixed(2)}
                </Chip>
              ))}
            </SimpleGrid>
          </Chip.Group>
        </Stack>
        <Stack gap={4}>
          <Button
            variant="light"
            disabled={!isLive(status)}
            loading={status.state === 'zeroing'}
            onClick={() => void run(() => api.zero())}
          >
            Zero now
          </Button>
          <Text size="xs" c="dimmed">
            {VENT}
          </Text>
        </Stack>
        <Stack gap={4}>
          <Text size="sm" fw={500}>
            Lung pressure sensor
          </Text>
          <SegmentedControl
            size="xs"
            value={status.lung_sensor}
            onChange={v => void run(() => api.update({ lung_sensor: v as Status['lung_sensor'] }))}
            data={[
              { value: 'v1', label: 'V1 (normal)' },
              { value: 'v2', label: 'V2 (alternate)' },
            ]}
          />
          <Text size="xs" c="dimmed">
            Use V1 unless your lung uses the alternate V2 sensor. Switching zeros all channels again. {VENT}
          </Text>
        </Stack>
        {error && (
          <Alert color="red" p="xs">
            <Text size="sm">{error}</Text>
          </Alert>
        )}
      </Stack>
    </Card>
  );
}

function Readouts({ status, sample }: { status: Status; sample: Sample | null }) {
  const r = sample?.reading;
  const fixed = (v: number | undefined, digits: number) => (v === undefined ? '–' : v.toFixed(digits));
  return (
    <SimpleGrid cols={{ base: 2, md: 5 }} spacing="sm">
      <Stat label="Proximal pressure" swatch={PRESSURE_LINES[0]} value={fixed(r?.proximal_cmh2o, 2)} unit="cmH₂O" />
      <Stat label="Lung pressure" swatch={PRESSURE_LINES[1]} value={fixed(r?.lung_cmh2o, 2)} unit="cmH₂O" />
      <Stat
        label="Volume"
        swatch={VOLUME_LINES[0]}
        value={sample?.volume_ml?.toString() ?? '–'}
        unit="mL"
        note={status.pvl ? undefined : 'Load a .pvl file'}
      />
      <Stat label="High pressure" value={fixed(r?.high_psi, 1)} unit="psi" />
      <Stat label="User input" value={fixed(r?.user_volts, 2)} unit="V" />
    </SimpleGrid>
  );
}

function Stat(props: { label: string; value: string; unit: string; swatch?: Line; note?: string }) {
  const { label, value, unit, swatch, note } = props;
  return (
    <Card withBorder padding="sm">
      <Group gap={6} wrap="nowrap">
        {swatch && <Swatch line={swatch} />}
        <Text size="xs" c="dimmed" truncate>
          {label}
        </Text>
      </Group>
      <Text fz={22} fw={600} ff="monospace" style={{ fontVariantNumeric: 'tabular-nums', whiteSpace: 'nowrap' }}>
        {value} <Unit>{unit}</Unit>
      </Text>
      {note && (
        <Text size="xs" c="dimmed">
          {note}
        </Text>
      )}
    </Card>
  );
}

function RawCounts({ status, sample }: { status: Status; sample: Sample | null }) {
  const z = status.zero;
  return (
    <Text size="xs" c="dimmed" ff="monospace" style={{ whiteSpace: 'pre-wrap' }}>
      {'Raw: '}
      {sample ? sample.raw.map((v, i) => `v${i} ${v}`).join(' · ') : '–'}
      {z && `   |   Zero: proximal ${z.proximal} · lung ${z.lung} · high ${z.high} · user ${z.user}`}
    </Text>
  );
}
