import { clamp } from "@/lib/colour";
import type { BulbPreview } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { ChevronDown, Loader2, PowerOff, WifiOff } from "lucide-react";
import { useState } from "react";

interface LivePreviewBarProps {
  preview?: BulbPreview;
}

export function LivePreviewBar({ preview }: LivePreviewBarProps) {
  const [expanded, setExpanded] = useState(false);

  const reachability = preview?.reachability ?? "checking";
  const isOnline = reachability === "online";
  const isOffline = reachability === "offline";
  const isChecking = reachability === "checking";

  const enabled = preview?.enabled ?? false;
  const effectiveV = isOnline ? clamp(preview?.effective_v ?? 0, 0, 1) : 0;
  const effectivePct = Math.round(effectiveV * 100);
  const isLit = isOnline && enabled && effectiveV > 0;
  const hex = preview?.hex ?? "#000000";
  const rgb = preview?.rgb ?? { r: 0, g: 0, b: 0 };

  const compactSummary = isOffline
    ? "Bulb offline — controls unlock when power returns"
    : isChecking
      ? "Checking reachability…"
      : !enabled
        ? "Powered off"
        : effectiveV === 0
          ? "0%"
          : `${hex.toUpperCase()} · ${effectivePct}%`;

  return (
    <section
      aria-label="Live output preview"
      className={cn(
        "mt-2.5 overflow-hidden rounded-xl border transition-colors",
        isOffline
          ? "border-destructive/35 bg-destructive/10"
          : "border-border bg-surface/65",
      )}
    >
      <button
        type="button"
        aria-expanded={expanded}
        onClick={() => setExpanded((prev) => !prev)}
        className="flex w-full cursor-pointer items-center justify-between gap-3 px-3.5 py-2 text-left transition-colors hover:bg-surface-elevated/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
      >
        <div className="flex min-w-0 items-center gap-2.5">
          {isOffline ? (
            <WifiOff className="h-3.5 w-3.5 shrink-0 text-red-300" />
          ) : isChecking ? (
            <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-muted-foreground" />
          ) : (
            <span
              className="h-2.5 w-2.5 shrink-0 rounded-full border border-white/15 transition-shadow"
              style={{
                backgroundColor: isLit ? hex : "#474263",
                boxShadow: isLit ? `0 0 10px 1px ${hex}99` : "none",
              }}
            />
          )}
          <span className="text-[11px] font-semibold tracking-wider text-muted-foreground uppercase">
            Live Output
          </span>
          {!expanded && (
            <span
              className={cn(
                "truncate text-xs",
                isOffline
                  ? "text-red-200/90"
                  : isLit
                    ? "font-mono text-foreground/85"
                    : "text-muted-foreground",
              )}
            >
              {compactSummary}
            </span>
          )}
        </div>

        <ChevronDown
          className={cn(
            "h-4 w-4 shrink-0 text-muted-foreground transition-transform",
            expanded && "rotate-180",
          )}
        />
      </button>

      {expanded && (
        <div className="flex flex-wrap items-center gap-4 border-t border-border/60 px-4 py-3.5">
          <div className="flex min-w-0 items-center gap-3.5">
            <div
              className={cn(
                "flex h-11 w-11 shrink-0 items-center justify-center rounded-xl border transition-all",
                isLit
                  ? "border-white/20"
                  : isOffline
                    ? "border-destructive/40 bg-destructive/15 text-red-300"
                    : "border-border bg-background/80 text-muted-foreground",
              )}
              style={
                isLit
                  ? {
                      backgroundColor: hex,
                      boxShadow: `0 0 26px -4px ${hex}cc`,
                    }
                  : undefined
              }
            >
              {isOffline ? (
                <WifiOff className="h-4.5 w-4.5" />
              ) : isChecking ? (
                <Loader2 className="h-4.5 w-4.5 animate-spin" />
              ) : !isLit ? (
                <PowerOff className="h-4 w-4" />
              ) : null}
            </div>

            <div className="min-w-0">
              {isLit && (
                <div className="font-mono text-sm font-semibold text-foreground uppercase">
                  {hex}
                </div>
              )}
              <p className="truncate text-xs text-muted-foreground">
                {isOffline
                  ? "Bulb is offline — controls unlock automatically when power returns"
                  : isChecking
                    ? "Checking bulb reachability…"
                    : !enabled
                      ? "Powered off"
                      : effectiveV === 0
                        ? "Dark (0% output)"
                        : `RGB ${rgb.r}, ${rgb.g}, ${rgb.b}`}
              </p>
            </div>
          </div>

          <div className="ml-auto flex min-w-44 flex-1 flex-col gap-1.5 sm:max-w-xs">
            <div className="flex items-center justify-between text-[11px]">
              <span className="font-medium tracking-wider text-muted-foreground uppercase">
                Brightness
              </span>
              <span className="font-mono font-semibold text-foreground tabular-nums">
                {isOnline ? `${effectivePct}%` : "—"}
              </span>
            </div>

            <div
              role="meter"
              aria-label="Effective brightness"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={isOnline ? effectivePct : 0}
              className="h-2 w-full overflow-hidden rounded-full border border-border/80 bg-background/90"
            >
              <div
                className="h-full rounded-full transition-[width,background-color] duration-75"
                style={{
                  width: `${isOnline ? effectivePct : 0}%`,
                  background: isLit
                    ? `linear-gradient(90deg, rgba(168,85,247,0.85) 0%, ${hex} 100%)`
                    : "rgba(148, 163, 184, 0.25)",
                }}
              />
            </div>
          </div>
        </div>
      )}
    </section>
  );
}
