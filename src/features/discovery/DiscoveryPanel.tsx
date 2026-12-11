import { useEffect, useMemo, useState } from "react";
import {
  ArrowRight,
  CheckCircle2,
  Loader2,
  Radar,
  RefreshCw,
  Wifi,
  X,
} from "lucide-react";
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
} from "@/lib/ipc";

interface DiscoveryPanelProps {
  savedBulbs: BulbConfig[];
  onConnect: (request: ConnectBulbRequest) => Promise<BulbConfig>;
  onSelectBulb: (id: string) => void;
  onClose?: () => void;
}

export function DiscoveryPanel({
  savedBulbs,
  onConnect,
  onSelectBulb,
  onClose,
}: DiscoveryPanelProps) {
  const [discovered, setDiscovered] = useState<DiscoveredBulb[]>([]);
  const [namesByMac, setNamesByMac] = useState<Record<string, string>>({});
  const [connectingMac, setConnectingMac] = useState<string | null>(null);
  const [scanRun, setScanRun] = useState(0);
  const [scanning, setScanning] = useState(true);
  const [slowHintVisible, setSlowHintVisible] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const savedByMac = useMemo(() => {
    const map = new Map<string, BulbConfig>();
    for (const bulb of savedBulbs) {
      map.set(bulb.mac.toLowerCase(), bulb);
    }
    return map;
  }, [savedBulbs]);

  useEffect(() => {
    let cancelled = false;

    const hintTimer = window.setTimeout(() => {
      if (!cancelled) {
        setSlowHintVisible(true);
      }
    }, 5_000);

    startDiscovery((bulb) => {
      if (cancelled) return;
      setDiscovered((prev) => {
        const idx = prev.findIndex((item) => item.mac === bulb.mac);
        if (idx === -1) return [...prev, bulb];
        const next = [...prev];
        next[idx] = bulb;
        return next;
      });
    }).catch((err: unknown) => {
      if (cancelled) return;
      setScanning(false);
      setError(err instanceof Error ? err.message : String(err));
    });

    return () => {
      cancelled = true;
      window.clearTimeout(hintTimer);
      void stopDiscovery();
    };
  }, [scanRun]);

  function defaultNameForRow(index: number): string {
    return `Bulb ${savedBulbs.length + index + 1}`;
  }

  function handleRescan() {
    setDiscovered([]);
    setError(null);
    setSlowHintVisible(false);
    setScanning(true);
    setScanRun((n) => n + 1);
  }

  async function handleConnect(bulb: DiscoveredBulb, rowIndex: number) {
    const name = (namesByMac[bulb.mac] ?? defaultNameForRow(rowIndex)).trim();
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
            Broadcasting on your local subnet for Philips WiZ bulbs. Bulbs
            appear live as they answer — give a scan around 5 seconds to hear
            every device.
          </p>
        </div>

        <div className="flex items-center gap-2">
          <Button variant="secondary" size="sm" onClick={handleRescan}>
            <RefreshCw className="h-3.5 w-3.5" />
            Rescan
          </Button>
          {onClose && (
            <Button
              variant="ghost"
              size="icon"
              aria-label="Close discovery"
              onClick={onClose}
            >
              <X className="h-4 w-4" />
            </Button>
          )}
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
              {scanning
                ? "Listening for WiZ bulbs…"
                : "Discovery is not running"}
            </p>
            <p className="mt-1.5 max-w-md text-xs leading-relaxed text-muted-foreground">
              {slowHintVisible
                ? "Nothing has answered yet. Make sure your bulbs are powered on at the wall switch and on the same local network, then try Rescan."
                : "Devices will show up here automatically as soon as they reply."}
            </p>
          </div>
        ) : (
          <ul className="flex flex-col gap-3">
            {discovered.map((bulb, index) => {
              const saved = savedByMac.get(bulb.mac.toLowerCase());
              const isSaved = Boolean(saved) || bulb.already_saved;
              const isConnecting = connectingMac === bulb.mac;
              const inputValue =
                namesByMac[bulb.mac] ?? defaultNameForRow(index);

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
                        void handleConnect(bulb, index);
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
