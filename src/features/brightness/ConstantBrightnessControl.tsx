import { Input } from "@/components/ui/input";
import { clamp } from "@/lib/colour";
import { useState } from "react";

interface ConstantBrightnessControlProps {
  value: number;
  disabled?: boolean;
  onChange: (value: number) => void;
}

export function ConstantBrightnessControl({
  value,
  disabled = false,
  onChange,
}: ConstantBrightnessControlProps) {
  const [draft, setDraft] = useState<string | null>(null);
  const clamped = clamp(value, 0, 1);
  const percent = Math.round(clamped * 100);
  const inputDisplay = draft ?? clamped.toFixed(2);

  function handleNumericChange(raw: string) {
    setDraft(raw);
    const parsed = Number(raw);
    if (!Number.isFinite(parsed) || raw.trim() === "") return;
    onChange(clamp(parsed, 0, 1));
  }

  return (
    <div className="flex flex-col gap-5">
      <div className="flex items-baseline justify-between">
        <div>
          <span className="text-4xl font-semibold tracking-tight text-foreground tabular-nums">
            {percent}%
          </span>
          {clamped === 0 && (
            <span className="ml-2.5 text-xs text-muted-foreground">
              Bulb off
            </span>
          )}
        </div>

        <label className="flex items-center gap-2">
          <span className="text-[11px] font-medium tracking-wider text-muted-foreground uppercase">
            Value
          </span>
          <Input
            type="number"
            min={0}
            max={1}
            step={0.01}
            disabled={disabled}
            value={inputDisplay}
            onChange={(e) => handleNumericChange(e.target.value)}
            onBlur={() => setDraft(null)}
            aria-label="Constant brightness (0 to 1)"
            className="h-8 w-20 px-2.5 text-right font-mono text-xs tabular-nums"
          />
        </label>
      </div>

      <input
        type="range"
        min={0}
        max={1}
        step={0.01}
        disabled={disabled}
        value={clamped}
        aria-label="Constant brightness slider"
        onChange={(e) => {
          setDraft(null);
          onChange(clamp(Number(e.target.value), 0, 1));
        }}
        className="wizzard-slider w-full disabled:cursor-not-allowed disabled:opacity-50"
        style={{
          background: `linear-gradient(to right, rgba(168, 85, 247, 0.85) 0%, rgba(192, 132, 252, 0.95) ${percent}%, #121024 ${percent}%, #121024 100%)`,
        }}
      />

      <div className="flex items-center justify-between text-[11px] text-muted-foreground/80 tabular-nums">
        <span>0.00 (Off)</span>
        <span>0.50</span>
        <span>1.00 (Max)</span>
      </div>
    </div>
  );
}
