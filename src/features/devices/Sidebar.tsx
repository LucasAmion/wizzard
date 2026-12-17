import { Button } from "@/components/ui/button";
import { hsvToHex } from "@/lib/colour";
import type { BulbConfig, BulbPreview } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { Plus, Sparkles } from "lucide-react";

interface SidebarProps {
  bulbs: BulbConfig[];
  previewsById: Record<string, BulbPreview>;
  selectedBulbId: string | null;
  discoveryOpen: boolean;
  onSelectBulb: (id: string) => void;
  onOpenDiscovery: () => void;
}

export function Sidebar({
  bulbs,
  previewsById,
  selectedBulbId,
  discoveryOpen,
  onSelectBulb,
  onOpenDiscovery,
}: SidebarProps) {
  const onlineCount = bulbs.filter(
    (b) => previewsById[b.id]?.reachability === "online",
  ).length;
  const activeCount = bulbs.filter((b) => {
    const preview = previewsById[b.id];
    return preview?.reachability === "online" && preview.enabled;
  }).length;

  return (
    <aside className="flex h-full w-64 shrink-0 flex-col border-r border-border bg-sidebar">
      <div className="flex items-center gap-3 border-b border-border/70 px-5 py-5">
        <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-primary/20 text-accent shadow-[0_0_24px_-4px_rgba(168,85,247,0.7)] ring-1 ring-primary/40">
          <Sparkles className="h-4.5 w-4.5" />
        </div>
        <div className="min-w-0">
          <h1 className="text-base font-semibold tracking-tight text-foreground">
            WiZzard
          </h1>
          <p className="text-[11px] text-muted-foreground">
            {bulbs.length === 0
              ? "No bulbs saved"
              : `${activeCount} active · ${onlineCount}/${bulbs.length} online`}
          </p>
        </div>
      </div>

      <div className="flex flex-1 flex-col overflow-y-auto px-3 py-4">
        <div className="px-2 pb-2 text-[11px] font-semibold tracking-wider text-muted-foreground/80 uppercase">
          Saved Bulbs
        </div>

        {bulbs.length > 0 && (
          <nav className="flex flex-col gap-1" aria-label="Saved bulbs">
            {bulbs.map((bulb) => {
              const isSelected = !discoveryOpen && bulb.id === selectedBulbId;
              const preview = previewsById[bulb.id];
              const reachability = preview?.reachability ?? "checking";
              const isOnline = reachability === "online";
              const isOffline = reachability === "offline";
              const isChecking = reachability === "checking";
              const enabled = preview?.enabled ?? bulb.enabled;
              const effectiveV = preview?.effective_v ?? (enabled ? 1 : 0);
              const isLit = isOnline && enabled && effectiveV > 0;
              const dotHex = isLit
                ? (preview?.hex ??
                  hsvToHex(
                    bulb.colour.constant.colour,
                    bulb.brightness.constant.value,
                  ))
                : "#474263";

              const subtitle = isOffline
                ? "Offline"
                : isChecking
                  ? "Checking…"
                  : enabled
                    ? bulb.ip
                    : "Off";

              return (
                <button
                  key={bulb.id}
                  type="button"
                  onClick={() => onSelectBulb(bulb.id)}
                  className={cn(
                    "group relative flex w-full cursor-pointer items-center gap-3 rounded-lg px-3 py-2.5 text-left transition-all",
                    isSelected
                      ? "bg-surface-elevated text-foreground ring-1 ring-primary/45 shadow-[0_0_20px_-10px_rgba(168,85,247,0.8)]"
                      : "text-muted-foreground hover:bg-surface/80 hover:text-foreground",
                  )}
                >
                  {isSelected && (
                    <span className="absolute inset-y-2 left-0 w-0.5 rounded-r-full bg-primary" />
                  )}
                  <span
                    className={cn(
                      "h-2.5 w-2.5 shrink-0 rounded-full transition-shadow",
                      isOffline && "bg-transparent ring-2 ring-red-400/75",
                      isChecking && "animate-pulse bg-muted-foreground/50",
                    )}
                    style={
                      isOnline
                        ? {
                            backgroundColor: dotHex,
                            boxShadow: isLit
                              ? `0 0 10px 1px ${dotHex}88`
                              : "none",
                          }
                        : undefined
                    }
                  />
                  <div className="min-w-0 flex-1">
                    <div
                      className={cn(
                        "truncate text-sm font-medium",
                        isOffline && "text-muted-foreground",
                      )}
                    >
                      {bulb.name}
                    </div>
                    <div
                      className={cn(
                        "truncate text-[11px]",
                        isOffline
                          ? "text-red-300/80"
                          : "text-muted-foreground/80",
                      )}
                    >
                      {subtitle}
                    </div>
                  </div>
                </button>
              );
            })}
          </nav>
        )}

        <div className="mt-3 px-0.5">
          <Button
            variant={discoveryOpen ? "default" : "secondary"}
            className="w-full justify-start"
            onClick={onOpenDiscovery}
          >
            <Plus className="h-4 w-4" />
            Add bulb
          </Button>
        </div>
      </div>
    </aside>
  );
}
