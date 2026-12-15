import { useEffect, useRef, useState } from "react";
import { ChevronDown, Pipette } from "lucide-react";
import { HsvColorPicker } from "react-colorful";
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

interface ConstantColourControlProps {
  colour: Hsv;
  onChange: (colour: Hsv) => void;
}

export function ConstantColourControl({
  colour,
  onChange,
}: ConstantColourControlProps) {
  const [open, setOpen] = useState(false);
  const [hexDraft, setHexDraft] = useState<string | null>(null);
  const [channelDraft, setChannelDraft] = useState<{
    field: "h" | "s" | "v";
    value: string;
  } | null>(null);

  const containerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;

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
  }, [open]);

  const hex = hsvToHex(colour);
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
        aria-expanded={open}
        aria-haspopup="dialog"
        onClick={() => setOpen((prev) => !prev)}
        className={cn(
          "flex w-full cursor-pointer items-center justify-between gap-4 rounded-xl border bg-surface px-3.5 py-3 text-left transition-all hover:border-border-strong focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60",
          open ? "border-primary/70 ring-1 ring-primary/40" : "border-border",
        )}
      >
        <div className="flex min-w-0 items-center gap-3.5">
          <span
            className="h-11 w-11 shrink-0 rounded-xl border border-white/15 transition-shadow"
            style={{
              backgroundColor: hex,
              boxShadow: `0 0 24px -4px ${hex}aa`,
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
              open && "rotate-180",
            )}
          />
        </div>
      </button>

      {open && (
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
        </div>
      )}
    </div>
  );
}
