import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { formatMac } from "@/lib/colour";
import {
  startDiscovery,
  stopDiscovery,
  type BulbConfig,
  type ConnectBulbRequest,
  type DiscoveredBulb,
  type DiscoveryEvent,
} from "@/lib/ipc";
import {
  ArrowRight,
  CheckCircle2,
  Loader2,
  Radar,
  RefreshCw,
  Square,
  Wifi,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

const SCAN_DURATION_MS = 5_000;

interface DiscoveryPanelProps {
  savedBulbs: BulbConfig[];
  onConnect: (request: ConnectBulbRequest) => Promise<BulbConfig>;
  onSelectBulb: (id: string) => void;
}

function nextDefaultBulbName(
  savedBulbs: BulbConfig[],
  assignedNames: Record<string, string>,
): string {
  const used = new Set<string>();
  for (const bulb of savedBulbs) {
    used.add(bulb.name.trim().toLowerCase());
  }
  for (const name of Object.values(assignedNames)) {
    used.add(name.trim().toLowerCase());
  }

  let n = 1;
  while (used.has(`bulb ${n}`)) {
    n += 1;
  }
  return `Bulb ${n}`;
}

export function DiscoveryPanel({
  savedBulbs,
  onConnect,
  onSelectBulb,
}: DiscoveryPanelProps) {
  const [discovered, setDiscovered] = useState<DiscoveredBulb[]>([]);
  const [namesByMac, setNamesByMac] = useState<Record<string, string>>({});
  const [connectingMac, setConnectingMac] = useState<string | null>(null);
  const [scanRun, setScanRun] = useState(0);
  const [scanning, setScanning] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const savedBulbsRef = useRef(savedBulbs);
  useEffect(() => {
    savedBulbsRef.current = savedBulbs;
  }, [savedBulbs]);

  const activeScanIdRef = useRef<number | null>(null);
  const stopRequestedRef = useRef(false);

  const savedByMac = useMemo(() => {
    const map = new Map<string, BulbConfig>();
    for (const bulb of savedBulbs) {
      map.set(bulb.mac.toLowerCase(), bulb);
    }
    return map;
  }, [savedBulbs]);

  useEffect(() => {
    let cancelled = false;
    stopRequestedRef.current = false;
    activeScanIdRef.current = null;

    function handleEvent(event: DiscoveryEvent) {
      if (cancelled || stopRequestedRef.current) return;
      if (event.kind === "finished") {
        activeScanIdRef.current = null;
        setScanning(false);
        return;
      }

      const { bulb } = event;
      setDiscovered((prev) => {
        const idx = prev.findIndex((item) => item.mac === bulb.mac);
        if (idx === -1) return [...prev, bulb];
        const next = [...prev];
        next[idx] = bulb;
        return next;
      });
      const alreadySaved =
        bulb.already_saved ||
        savedBulbsRef.current.some(
          (saved) => saved.mac.toLowerCase() === bulb.mac.toLowerCase(),
        );
      if (!alreadySaved) {
        setNamesByMac((prev) => {
          if (prev[bulb.mac] !== undefined) return prev;
          return {
            ...prev,
            [bulb.mac]: nextDefaultBulbName(savedBulbsRef.current, prev),
          };
        });
      }
    }

    startDiscovery(handleEvent, SCAN_DURATION_MS)
      .then((scanId) => {
        if (cancelled || stopRequestedRef.current) {
          void stopDiscovery(scanId);
          return;
        }
        activeScanIdRef.current = scanId;
      })
      .catch((err: unknown) => {
        if (cancelled || stopRequestedRef.current) return;
        setScanning(false);
        setError(err instanceof Error ? err.message : String(err));
      });

    return () => {
      cancelled = true;
      const scanId = activeScanIdRef.current;
      activeScanIdRef.current = null;
      if (scanId !== null) {
        void stopDiscovery(scanId);
      }
    };
  }, [scanRun]);

  function handleStop() {
    stopRequestedRef.current = true;
    setScanning(false);
    const scanId = activeScanIdRef.current;
    activeScanIdRef.current = null;
    if (scanId !== null) {
      void stopDiscovery(scanId);
    }
  }

  function handleRescan() {
    setDiscovered([]);
    setNamesByMac({});
    setError(null);
    setScanning(true);
    setScanRun((n) => n + 1);
  }

  async function handleConnect(bulb: DiscoveredBulb) {
    const name = (namesByMac[bulb.mac] ?? "").trim();
    if (!name) return;

    setConnectingMac(bulb.mac);
    setError(null);
    try {
      await onConnect({
        name,
        mac: bulb.mac,
        ip: bulb.ip,
        port: bulb.port,
        model: bulb.model,
        firmware: bulb.firmware,
      });
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setConnectingMac(null);
    }
  }

  return (
    <div className="mx-auto flex h-full w-full max-w-4xl flex-col p-6">
      <div className="flex flex-wrap items-start justify-between gap-4 border-b border-border/80 pb-5">
        <div>
          <div className="flex items-center gap-2.5">
            <h2 className="text-2xl font-semibold tracking-tight text-foreground">
              Discover Bulbs
            </h2>
            {scanning && (
              <Badge variant="default" className="gap-1.5">
                <Loader2 className="h-3 w-3 animate-spin" />
                Scanning LAN
              </Badge>
            )}
          </div>
          <p className="mt-1.5 text-sm text-muted-foreground">
            Scans your local subnet for 5 seconds and lists Philips WiZ bulbs as
            they reply. Use Rescan to run another pass.
          </p>
        </div>

        <div className="flex items-center gap-2">
          <Button
            variant="secondary"
            size="sm"
            disabled={scanning}
            onClick={handleRescan}
            className="w-28"
          >
            <RefreshCw
              className={scanning ? "h-3.5 w-3.5 animate-spin" : "h-3.5 w-3.5"}
            />
            {scanning ? "Scanning…" : "Rescan"}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            onClick={handleStop}
            disabled={!scanning}
            aria-hidden={!scanning}
            tabIndex={scanning ? 0 : -1}
            className={scanning ? undefined : "invisible pointer-events-none"}
          >
            <Square className="h-3 w-3 fill-current" />
            Stop
          </Button>
        </div>
      </div>

      {error && (
        <div
          role="alert"
          className="mt-4 rounded-xl border border-destructive/40 bg-destructive/15 px-4 py-3 text-sm text-red-200"
        >
          {error}
        </div>
      )}

      <div className="mt-5 flex-1 overflow-y-auto">
        {discovered.length === 0 ? (
          <div className="flex flex-col items-center justify-center rounded-2xl border border-dashed border-border-strong bg-card/50 px-6 py-16 text-center">
            <div className="mb-4 flex h-12 w-12 items-center justify-center rounded-2xl bg-primary/15 text-accent ring-1 ring-primary/35">
              <Radar
                className={scanning ? "h-6 w-6 animate-pulse" : "h-6 w-6"}
              />
            </div>
            <p className="text-sm font-medium text-foreground">
              {scanning ? "Listening for WiZ bulbs…" : "No WiZ bulbs found"}
            </p>
            <p className="mt-1.5 max-w-md text-xs leading-relaxed text-muted-foreground">
              {scanning
                ? "Devices will appear here automatically as soon as they reply."
                : "Make sure your bulbs are powered on at the wall switch and on the same local network, then click Rescan."}
            </p>
          </div>
        ) : (
          <ul className="flex flex-col gap-3">
            {discovered.map((bulb) => {
              const saved = savedByMac.get(bulb.mac.toLowerCase());
              const isSaved = Boolean(saved) || bulb.already_saved;
              const isConnecting = connectingMac === bulb.mac;
              const inputValue = namesByMac[bulb.mac] ?? "";

              return (
                <li
                  key={bulb.mac}
                  className="flex flex-wrap items-center justify-between gap-4 rounded-2xl border border-border bg-card px-5 py-4 transition-colors hover:border-border-strong"
                >
                  <div className="flex min-w-0 items-center gap-3.5">
                    <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-surface-elevated text-accent ring-1 ring-border">
                      <Wifi className="h-4.5 w-4.5" />
                    </div>
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="font-mono text-sm font-medium text-foreground">
                          {bulb.ip}
                        </span>
                        {bulb.bulb_class && (
                          <Badge variant="default">{bulb.bulb_class}</Badge>
                        )}
                        {isSaved && (
                          <Badge variant="success">
                            <CheckCircle2 className="h-3 w-3" />
                            Saved
                          </Badge>
                        )}
                      </div>
                      <div className="mt-1 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                        <span className="font-mono">{formatMac(bulb.mac)}</span>
                        {bulb.model && (
                          <>
                            <span aria-hidden="true">•</span>
                            <span>{bulb.model}</span>
                          </>
                        )}
                        {bulb.firmware && (
                          <>
                            <span aria-hidden="true">•</span>
                            <span>fw {bulb.firmware}</span>
                          </>
                        )}
                      </div>
                    </div>
                  </div>

                  {saved ? (
                    <div className="flex items-center gap-2">
                      <span className="text-xs text-muted-foreground">
                        {saved.name}
                      </span>
                      <Button
                        variant="secondary"
                        size="sm"
                        onClick={() => onSelectBulb(saved.id)}
                      >
                        Open
                        <ArrowRight className="h-3.5 w-3.5" />
                      </Button>
                    </div>
                  ) : (
                    <form
                      className="flex items-center gap-2"
                      onSubmit={(e) => {
                        e.preventDefault();
                        void handleConnect(bulb);
                      }}
                    >
                      <Input
                        value={inputValue}
                        onChange={(e) =>
                          setNamesByMac((prev) => ({
                            ...prev,
                            [bulb.mac]: e.target.value,
                          }))
                        }
                        aria-label={`Name for bulb ${bulb.ip}`}
                        placeholder="Bulb name"
                        disabled={isSaved || isConnecting}
                        className="w-40"
                      />
                      <Button
                        type="submit"
                        size="sm"
                        disabled={
                          isSaved ||
                          isConnecting ||
                          inputValue.trim().length === 0
                        }
                      >
                        {isConnecting ? (
                          <>
                            <Loader2 className="h-3.5 w-3.5 animate-spin" />
                            Connecting
                          </>
                        ) : (
                          "Connect"
                        )}
                      </Button>
                    </form>
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </div>
  );
}
