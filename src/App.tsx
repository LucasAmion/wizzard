import { BulbConfigPanel } from "@/features/devices/BulbConfigPanel";
import { BulbHeader } from "@/features/devices/BulbHeader";
import { EmptyState } from "@/features/devices/EmptyState";
import { Sidebar } from "@/features/devices/Sidebar";
import { DiscoveryPanel } from "@/features/discovery/DiscoveryPanel";
import { clamp, normaliseHsv } from "@/lib/colour";
import {
  connectBulb,
  forgetBulb,
  getAppState,
  renameBulb,
  setBulbEnabled,
  setConstantBrightness,
  setConstantColour,
  type BulbConfig,
  type ConnectBulbRequest,
  type Hsv,
} from "@/lib/ipc";
import { useEffect, useRef, useState } from "react";

interface CoalescedSlot<T> {
  inFlight: boolean;
  pending: T | null;
}

export default function App() {
  const [bulbs, setBulbs] = useState<BulbConfig[]>([]);
  const [selectedBulbId, setSelectedBulbId] = useState<string | null>(null);
  const [discoveryOpen, setDiscoveryOpen] = useState(false);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const colourSlotsRef = useRef<Map<string, CoalescedSlot<Hsv>>>(new Map());
  const brightnessSlotsRef = useRef<Map<string, CoalescedSlot<number>>>(
    new Map(),
  );

  useEffect(() => {
    let cancelled = false;
    getAppState()
      .then((state) => {
        if (cancelled) return;
        setBulbs(state.bulbs);
        if (state.bulbs.length > 0) {
          setSelectedBulbId(state.bulbs[0].id);
        }
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        setError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  const selectedBulb =
    bulbs.find((bulb) => bulb.id === selectedBulbId) ?? bulbs[0] ?? null;

  function replaceBulb(updated: BulbConfig) {
    setBulbs((prev) =>
      prev.map((bulb) => (bulb.id === updated.id ? updated : bulb)),
    );
  }

  function flushCoalesced<T>(
    map: Map<string, CoalescedSlot<T>>,
    id: string,
    nextValue: T,
    send: (value: T) => Promise<BulbConfig>,
  ) {
    let slot = map.get(id);
    if (!slot) {
      slot = { inFlight: false, pending: null };
      map.set(id, slot);
    }
    slot.pending = nextValue;
    if (slot.inFlight) return;

    const drain = async (activeSlot: CoalescedSlot<T>) => {
      activeSlot.inFlight = true;
      try {
        while (activeSlot.pending !== null) {
          const current = activeSlot.pending;
          activeSlot.pending = null;
          await send(current);
        }
      } catch (err: unknown) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        activeSlot.inFlight = false;
      }
    };
    void drain(slot);
  }

  async function handleConnectBulb(
    request: ConnectBulbRequest,
  ): Promise<BulbConfig> {
    const added = await connectBulb(request);
    setBulbs((prev) => [...prev, added]);
    setSelectedBulbId((current) => current ?? added.id);
    return added;
  }

  async function handleRename(id: string, name: string) {
    setBusy(true);
    setError(null);
    try {
      const updated = await renameBulb(id, name);
      replaceBulb(updated);
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleTogglePower(id: string, enabled: boolean) {
    setBusy(true);
    setError(null);
    try {
      const updated = await setBulbEnabled(id, enabled);
      replaceBulb(updated);
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleForget(id: string) {
    setBusy(true);
    setError(null);
    try {
      await forgetBulb(id);
      colourSlotsRef.current.delete(id);
      brightnessSlotsRef.current.delete(id);
      setBulbs((prev) => {
        const remaining = prev.filter((b) => b.id !== id);
        if (selectedBulbId === id) {
          setSelectedBulbId(remaining[0]?.id ?? null);
        }
        return remaining;
      });
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  function handleChangeColour(id: string, colour: Hsv) {
    const normalised = normaliseHsv(colour);
    setError(null);
    setBulbs((prev) =>
      prev.map((bulb) =>
        bulb.id === id
          ? {
              ...bulb,
              colour: {
                ...bulb.colour,
                constant: { colour: normalised },
              },
            }
          : bulb,
      ),
    );
    flushCoalesced(colourSlotsRef.current, id, normalised, (c) =>
      setConstantColour(id, c),
    );
  }

  function handleChangeBrightness(id: string, value: number) {
    const clamped = clamp(value, 0, 1);
    setError(null);
    setBulbs((prev) =>
      prev.map((bulb) =>
        bulb.id === id
          ? {
              ...bulb,
              brightness: {
                ...bulb.brightness,
                constant: { value: clamped },
              },
            }
          : bulb,
      ),
    );
    flushCoalesced(brightnessSlotsRef.current, id, clamped, (v) =>
      setConstantBrightness(id, v),
    );
  }

  return (
    <div className="flex h-screen w-screen overflow-hidden bg-background text-foreground">
      <Sidebar
        bulbs={bulbs}
        selectedBulbId={selectedBulb?.id ?? null}
        discoveryOpen={discoveryOpen}
        onSelectBulb={(id) => {
          setSelectedBulbId(id);
          setDiscoveryOpen(false);
        }}
        onOpenDiscovery={() => setDiscoveryOpen(true)}
      />

      <main className="flex-1 overflow-y-auto">
        {loading ? (
          <div className="flex h-full items-center justify-center text-sm text-muted-foreground">
            Loading WiZzard…
          </div>
        ) : discoveryOpen ? (
          <DiscoveryPanel
            savedBulbs={bulbs}
            onConnect={handleConnectBulb}
            onSelectBulb={(id) => {
              setSelectedBulbId(id);
              setDiscoveryOpen(false);
            }}
          />
        ) : selectedBulb ? (
          <div className="mx-auto flex w-full max-w-5xl flex-col gap-6 p-6">
            {error && (
              <div
                role="alert"
                className="rounded-xl border border-destructive/40 bg-destructive/15 px-4 py-3 text-sm text-red-200"
              >
                {error}
              </div>
            )}

            <div className="rounded-2xl border border-border bg-card p-6 shadow-[0_24px_64px_-32px_rgba(0,0,0,0.9)]">
              <BulbHeader
                key={selectedBulb.id}
                bulb={selectedBulb}
                busy={busy}
                onRename={(name) => handleRename(selectedBulb.id, name)}
                onTogglePower={(enabled) =>
                  handleTogglePower(selectedBulb.id, enabled)
                }
                onForget={() => handleForget(selectedBulb.id)}
              />

              <BulbConfigPanel
                key={`config-${selectedBulb.id}`}
                bulb={selectedBulb}
                onChangeColour={(colour) =>
                  handleChangeColour(selectedBulb.id, colour)
                }
                onChangeBrightness={(value) =>
                  handleChangeBrightness(selectedBulb.id, value)
                }
              />
            </div>
          </div>
        ) : (
          <EmptyState onOpenDiscovery={() => setDiscoveryOpen(true)} />
        )}
      </main>
    </div>
  );
}
