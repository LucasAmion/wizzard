import { Input } from "@/components/ui/input";
import {
    clamp,
    hexToHsv,
    hsvToHex,
    hsvToPicker,
    normaliseHsv,
    pickerToHsv,
} from "@/lib/colour";
import type { Hsv } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { ChevronDown, Pipette, Star, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { HsvColorPicker } from "react-colorful";

interface ConstantColourControlProps {
  colour: Hsv;
  favouriteColours: string[];
  disabled?: boolean;
  onChange: (colour: Hsv) => void;
  onAddFavourite: (hex: string) => void;
  onRemoveFavourite: (hex: string) => void;
}

export function ConstantColourControl({
  colour,
  favouriteColours,
  disabled = false,
  onChange,
  onAddFavourite,
  onRemoveFavourite,
}: ConstantColourControlProps) {
  const [open, setOpen] = useState(false);
  const [hexDraft, setHexDraft] = useState<string | null>(null);
  const [channelDraft, setChannelDraft] = useState<{
    field: "h" | "s" | "v";
    value: string;
  } | null>(null);

  const containerRef = useRef<HTMLDivElement>(null);
  const isOpen = open && !disabled;

  useEffect(() => {
    if (!isOpen) return;

    function handleMouseDown(event: MouseEvent) {
      if (
        containerRef.current &&
        !containerRef.current.contains(event.target as Node)
      ) {
        setOpen(false);
      }
    }

    function handleKeyDown(event: KeyboardEvent) {
      if (event.key === "Escape") {
        setOpen(false);
      }
    }

    document.addEventListener("mousedown", handleMouseDown);
    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("mousedown", handleMouseDown);
      document.removeEventListener("keydown", handleKeyDown);
    };
  }, [isOpen]);

  const hex = hsvToHex(colour);
  const currentIsFavourite = favouriteColours.some(
    (fav) => fav.toLowerCase() === hex.toLowerCase(),
  );
  const hueDeg = Math.round(normaliseHsv(colour).h);
  const satPct = Math.round(clamp(colour.s, 0, 1) * 100);
  const valPct = Math.round(clamp(colour.v, 0, 1) * 100);

  function updateChannel(field: "h" | "s" | "v", raw: string) {
    setChannelDraft({ field, value: raw });
    const parsed = Number(raw);
    if (!Number.isFinite(parsed) || raw.trim() === "") return;

    if (field === "h") {
      onChange(normaliseHsv({ ...colour, h: clamp(parsed, 0, 360) }));
    } else if (field === "s") {
      onChange(normaliseHsv({ ...colour, s: clamp(parsed, 0, 100) / 100 }));
    } else {
      onChange(normaliseHsv({ ...colour, v: clamp(parsed, 0, 100) / 100 }));
    }
  }

  function handleHexChange(raw: string) {
    setHexDraft(raw);
    const parsed = hexToHsv(raw);
    if (parsed) {
      onChange(parsed);
    }
  }

  const hexDisplay = hexDraft ?? hex;
  const hDisplay =
    channelDraft?.field === "h" ? channelDraft.value : String(hueDeg);
  const sDisplay =
    channelDraft?.field === "s" ? channelDraft.value : String(satPct);
  const vDisplay =
    channelDraft?.field === "v" ? channelDraft.value : String(valPct);

  return (
    <div ref={containerRef} className="relative">
      <button
        type="button"
        disabled={disabled}
        aria-expanded={isOpen}
        aria-haspopup="dialog"
        onClick={() => {
          if (!disabled) setOpen((prev) => !prev);
        }}
        className={cn(
          "flex w-full items-center justify-between gap-4 rounded-xl border bg-surface px-3.5 py-3 text-left transition-all focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60",
          disabled
            ? "cursor-not-allowed border-border opacity-55"
            : "cursor-pointer hover:border-border-strong",
          isOpen ? "border-primary/70 ring-1 ring-primary/40" : "border-border",
        )}
      >
        <div className="flex min-w-0 items-center gap-3.5">
          <span
            className="h-11 w-11 shrink-0 rounded-xl border border-white/15 transition-shadow"
            style={{
              backgroundColor: hex,
              boxShadow: disabled ? "none" : `0 0 24px -4px ${hex}aa`,
            }}
          />
          <div className="min-w-0">
            <div className="font-mono text-sm font-semibold tracking-wide text-foreground uppercase">
              {hex}
            </div>
            <div className="mt-0.5 text-xs text-muted-foreground">
              H {hueDeg}° · S {satPct}% · V {valPct}%
            </div>
          </div>
        </div>

        <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
          <Pipette className="h-3.5 w-3.5 text-accent" />
          <ChevronDown
            className={cn(
              "h-4 w-4 transition-transform",
              isOpen && "rotate-180",
            )}
          />
        </div>
      </button>

      {isOpen && (
        <div
          role="dialog"
          aria-label="HSV colour picker"
          className="mt-3 rounded-2xl border border-border-strong bg-surface-elevated p-4 shadow-[0_24px_60px_-20px_rgba(0,0,0,0.95)]"
        >
          <div className="wizzard-hsv-picker">
            <HsvColorPicker
              color={hsvToPicker(colour)}
              onChange={(picked) => {
                setHexDraft(null);
                setChannelDraft(null);
                onChange(pickerToHsv(picked));
              }}
            />
          </div>

          <div className="mt-4 grid grid-cols-3 gap-2.5">
            <label className="flex flex-col gap-1">
              <span className="text-[11px] font-medium tracking-wider text-muted-foreground uppercase">
                H (°)
              </span>
              <Input
                type="number"
                min={0}
                max={360}
                step={1}
                value={hDisplay}
                onChange={(e) => updateChannel("h", e.target.value)}
                onBlur={() => setChannelDraft(null)}
                className="h-8 px-2.5 font-mono text-xs"
              />
            </label>

            <label className="flex flex-col gap-1">
              <span className="text-[11px] font-medium tracking-wider text-muted-foreground uppercase">
                S (%)
              </span>
              <Input
                type="number"
                min={0}
                max={100}
                step={1}
                value={sDisplay}
                onChange={(e) => updateChannel("s", e.target.value)}
                onBlur={() => setChannelDraft(null)}
                className="h-8 px-2.5 font-mono text-xs"
              />
            </label>

            <label className="flex flex-col gap-1">
              <span className="text-[11px] font-medium tracking-wider text-muted-foreground uppercase">
                V (%)
              </span>
              <Input
                type="number"
                min={0}
                max={100}
                step={1}
                value={vDisplay}
                onChange={(e) => updateChannel("v", e.target.value)}
                onBlur={() => setChannelDraft(null)}
                className="h-8 px-2.5 font-mono text-xs"
              />
            </label>
          </div>

          <label className="mt-3 flex items-center justify-between gap-3">
            <span className="text-[11px] font-medium tracking-wider text-muted-foreground uppercase">
              Hex
            </span>
            <Input
              type="text"
              value={hexDisplay}
              onChange={(e) => handleHexChange(e.target.value)}
              onBlur={() => setHexDraft(null)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  setHexDraft(null);
                }
              }}
              placeholder="#a855f7"
              spellCheck={false}
              className="h-8 w-36 px-2.5 font-mono text-xs uppercase"
            />
          </label>

          <div className="mt-3.5 border-t border-border/70 pt-3">
            <div className="flex items-center justify-between gap-2">
              <span className="text-[11px] font-medium tracking-wider text-muted-foreground uppercase">
                Favourites
              </span>
              <button
                type="button"
                onClick={() =>
                  currentIsFavourite
                    ? onRemoveFavourite(hex)
                    : onAddFavourite(hex)
                }
                aria-label={
                  currentIsFavourite
                    ? `Remove ${hex} from favourites`
                    : `Save ${hex} to favourites`
                }
                className={cn(
                  "inline-flex cursor-pointer items-center gap-1.5 rounded-lg border px-2 py-1 text-[11px] font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60",
                  currentIsFavourite
                    ? "border-primary/60 bg-primary/15 text-accent hover:bg-primary/25"
                    : "border-border bg-surface text-muted-foreground hover:border-border-strong hover:text-foreground",
                )}
              >
                <Star
                  className={cn(
                    "h-3 w-3",
                    currentIsFavourite && "fill-current",
                  )}
                />
                {currentIsFavourite ? "Saved" : "Save"}
              </button>
            </div>

            {favouriteColours.length > 0 ? (
              <div className="mt-2.5 flex flex-wrap gap-2">
                {favouriteColours.map((fav) => {
                  const isActive = fav.toLowerCase() === hex.toLowerCase();
                  return (
                    <div key={fav} className="group relative">
                      <button
                        type="button"
                        title={fav.toUpperCase()}
                        aria-label={`Apply favourite colour ${fav}`}
                        onClick={() => {
                          const parsed = hexToHsv(fav);
                          if (parsed) {
                            setHexDraft(null);
                            setChannelDraft(null);
                            onChange(parsed);
                          }
                        }}
                        className={cn(
                          "h-7 w-7 cursor-pointer rounded-lg border border-white/15 transition-transform hover:scale-105 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/70",
                          isActive &&
                            "ring-2 ring-primary ring-offset-2 ring-offset-surface-elevated",
                        )}
                        style={{ backgroundColor: fav }}
                      />
                      <button
                        type="button"
                        aria-label={`Remove favourite colour ${fav}`}
                        title={`Remove ${fav.toUpperCase()}`}
                        onClick={() => onRemoveFavourite(fav)}
                        className="absolute -top-1.5 -right-1.5 flex h-4 w-4 cursor-pointer items-center justify-center rounded-full border border-border-strong bg-background text-muted-foreground opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100 hover:border-destructive/60 hover:text-red-300 focus-visible:opacity-100 focus-visible:outline-none"
                      >
                        <X className="h-2.5 w-2.5" />
                      </button>
                    </div>
                  );
                })}
              </div>
            ) : (
              <p className="mt-2 text-xs text-muted-foreground/80">
                No saved colours yet.
              </p>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
