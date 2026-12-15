import { Plus, Sparkles } from "lucide-react";
import { Button } from "@/components/ui/button";
import { hsvToHex } from "@/lib/colour";
import type { BulbConfig } from "@/lib/ipc";
import { cn } from "@/lib/utils";

interface SidebarProps {
  bulbs: BulbConfig[];
  selectedBulbId: string | null;
  discoveryOpen: boolean;
  onSelectBulb: (id: string) => void;
  onOpenDiscovery: () => void;
}

export function Sidebar({
  bulbs,
  selectedBulbId,
  discoveryOpen,
  onSelectBulb,
  onOpenDiscovery,
}: SidebarProps) {
  const activeCount = bulbs.filter((b) => b.enabled).length;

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
              : `${activeCount} of ${bulbs.length} active`}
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
              const dotHex = bulb.enabled
                ? hsvToHex(
                    bulb.colour.constant.colour,
                    bulb.brightness.constant.value,
                  )
                : "#474263";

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
                    className="h-2.5 w-2.5 shrink-0 rounded-full transition-shadow"
                    style={{
                      backgroundColor: dotHex,
                      boxShadow: bulb.enabled
                        ? `0 0 10px 1px ${dotHex}88`
                        : "none",
                    }}
                  />
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-sm font-medium">
                      {bulb.name}
                    </div>
                    <div className="truncate text-[11px] text-muted-foreground/80">
                      {bulb.enabled ? bulb.ip : "Off"}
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
