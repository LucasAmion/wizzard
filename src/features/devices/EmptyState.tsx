import { Lightbulb, Plus } from "lucide-react";
import { Button } from "@/components/ui/button";

interface EmptyStateProps {
  onOpenDiscovery: () => void;
}

export function EmptyState({ onOpenDiscovery }: EmptyStateProps) {
  return (
    <div className="flex h-full flex-col items-center justify-center p-8 text-center">
      <div className="flex max-w-md flex-col items-center rounded-2xl border border-border bg-card/80 px-8 py-10 shadow-[0_20px_60px_-24px_rgba(0,0,0,0.85)]">
        <div className="mb-5 flex h-14 w-14 items-center justify-center rounded-2xl bg-primary/15 text-accent ring-1 ring-primary/35 shadow-[0_0_32px_-6px_rgba(168,85,247,0.75)]">
          <Lightbulb className="h-7 w-7" />
        </div>
        <h2 className="text-xl font-semibold tracking-tight text-foreground">
          No bulbs connected yet
        </h2>
        <p className="mt-2 text-sm leading-relaxed text-muted-foreground">
          Scan your local network to discover Philips WiZ bulbs and start
          controlling their colour and brightness in real time.
        </p>
        <Button className="mt-6" onClick={onOpenDiscovery}>
          <Plus className="h-4 w-4" />
          Discover bulbs
        </Button>
      </div>
    </div>
  );
}
