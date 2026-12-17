import { ConstantBrightnessControl } from "@/features/brightness/ConstantBrightnessControl";
import { ConstantColourControl } from "@/features/colour/ConstantColourControl";
import type { BulbConfig, Hsv } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { Palette, SunMedium } from "lucide-react";

interface BulbConfigPanelProps {
  bulb: BulbConfig;
  favouriteColours: string[];
  onChangeColour: (colour: Hsv) => void;
  onChangeBrightness: (value: number) => void;
  onAddFavourite: (hex: string) => void;
  onRemoveFavourite: (hex: string) => void;
}

export function BulbConfigPanel({
  bulb,
  favouriteColours,
  onChangeColour,
  onChangeBrightness,
  onAddFavourite,
  onRemoveFavourite,
}: BulbConfigPanelProps) {
  return (
    <div
      className={cn(
        "mt-6 grid grid-cols-1 gap-5 lg:grid-cols-2",
        !bulb.enabled && "opacity-75",
      )}
    >
      <section className="flex flex-col rounded-2xl border border-border bg-surface/50 p-5">
        <div className="flex items-center justify-between gap-2 pb-4">
          <div className="flex items-center gap-2">
            <Palette className="h-4 w-4 text-accent" />
            <h3 className="text-sm font-semibold tracking-tight text-foreground">
              Colour Source
            </h3>
          </div>
          {!bulb.enabled && (
            <span className="text-[11px] text-muted-foreground">
              Applies when powered on
            </span>
          )}
        </div>

        <div className="rounded-xl border border-primary/50 bg-card/85 p-4 shadow-[0_0_24px_-14px_rgba(168,85,247,0.85)]">
          <div className="mb-3.5 flex items-center justify-between">
            <span className="text-xs font-semibold tracking-wider text-accent uppercase">
              Constant
            </span>
            <span className="h-2 w-2 rounded-full bg-primary shadow-[0_0_8px_rgba(168,85,247,0.9)]" />
          </div>

          <ConstantColourControl
            colour={bulb.colour.constant.colour}
            favouriteColours={favouriteColours}
            onChange={onChangeColour}
            onAddFavourite={onAddFavourite}
            onRemoveFavourite={onRemoveFavourite}
          />
        </div>
      </section>

      <section className="flex flex-col rounded-2xl border border-border bg-surface/50 p-5">
        <div className="flex items-center justify-between gap-2 pb-4">
          <div className="flex items-center gap-2">
            <SunMedium className="h-4 w-4 text-accent" />
            <h3 className="text-sm font-semibold tracking-tight text-foreground">
              Intensity
            </h3>
          </div>
          {!bulb.enabled && (
            <span className="text-[11px] text-muted-foreground">
              Applies when powered on
            </span>
          )}
        </div>

        <div className="rounded-xl border border-primary/50 bg-card/85 p-4 shadow-[0_0_24px_-14px_rgba(168,85,247,0.85)]">
          <div className="mb-3.5 flex items-center justify-between">
            <span className="text-xs font-semibold tracking-wider text-accent uppercase">
              Constant
            </span>
            <span className="h-2 w-2 rounded-full bg-primary shadow-[0_0_8px_rgba(168,85,247,0.9)]" />
          </div>

          <ConstantBrightnessControl
            value={bulb.brightness.constant.value}
            onChange={onChangeBrightness}
          />
        </div>
      </section>
    </div>
  );
}
