import { BulbHeader } from "@/features/devices/BulbHeader";
import { EmptyState } from "@/features/devices/EmptyState";
import { Sidebar } from "@/features/devices/Sidebar";
import { DiscoveryPanel } from "@/features/discovery/DiscoveryPanel";
import {
  connectBulb,
  forgetBulb,
  getAppState,
  renameBulb,
  setBulbEnabled,
  type BulbConfig,
  type ConnectBulbRequest,
} from "@/lib/ipc";
import { useEffect, useState } from "react";

export default function App() {
  const [bulbs, setBulbs] = useState<BulbConfig[]>([]);
  const [selectedBulbId, setSelectedBulbId] = useState<string | null>(null);
  const [discoveryOpen, setDiscoveryOpen] = useState(false);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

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
            onClose={
              bulbs.length > 0 ? () => setDiscoveryOpen(false) : undefined
            }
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

              <div className="mt-6 rounded-xl border border-dashed border-border-strong bg-surface/40 px-5 py-8 text-center text-sm text-muted-foreground">
                Bulb connected — colour and brightness controls will appear
                here.
              </div>
            </div>
          </div>
        ) : (
          <EmptyState onOpenDiscovery={() => setDiscoveryOpen(true)} />
        )}
      </main>
    </div>
  );
}
