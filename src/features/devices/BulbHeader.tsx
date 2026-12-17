import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { formatMac } from "@/lib/colour";
import type { BulbConfig, BulbPreview } from "@/lib/ipc";
import {
  Check,
  Pencil,
  Signal,
  SignalHigh,
  SignalLow,
  SignalMedium,
  Trash2,
  X,
} from "lucide-react";
import { useState, type FormEvent } from "react";

function SignalIcon({ rssi }: { rssi: number }) {
  const tier =
    rssi >= -55
      ? { Icon: Signal, label: "Strong", className: "text-emerald-300" }
      : rssi >= -65
        ? { Icon: SignalHigh, label: "Good", className: "text-sky-300" }
        : rssi >= -75
          ? { Icon: SignalMedium, label: "Fair", className: "text-amber-300" }
          : { Icon: SignalLow, label: "Weak", className: "text-red-300" };
  const title = `${tier.label} Wi-Fi signal (${rssi} dBm)`;
  const { Icon } = tier;
  return (
    <span
      className={`inline-flex items-center ${tier.className}`}
      title={title}
      aria-label={title}
    >
      <Icon className="h-3.5 w-3.5" />
    </span>
  );
}

interface BulbHeaderProps {
  bulb: BulbConfig;
  preview?: BulbPreview;
  busy: boolean;
  onRename: (name: string) => Promise<void>;
  onTogglePower: (enabled: boolean) => Promise<void>;
  onForget: () => Promise<void>;
}

export function BulbHeader({
  bulb,
  preview,
  busy,
  onRename,
  onTogglePower,
  onForget,
}: BulbHeaderProps) {
  const [editing, setEditing] = useState(false);
  const [draftName, setDraftName] = useState(bulb.name);
  const [confirmForget, setConfirmForget] = useState(false);

  const reachability = preview?.reachability ?? "checking";
  const isOnline = reachability === "online";
  const isOffline = reachability === "offline";
  const powerDisabled = busy || !isOnline;

  async function handleSaveRename(event: FormEvent) {
    event.preventDefault();
    const trimmed = draftName.trim();
    if (!trimmed || trimmed === bulb.name) {
      setEditing(false);
      setDraftName(bulb.name);
      return;
    }
    await onRename(trimmed);
    setEditing(false);
  }

  return (
    <header className="flex flex-wrap items-start justify-between gap-4 border-b border-border/80 pb-5">
      <div className="min-w-0 flex-1">
        {editing ? (
          <form
            onSubmit={handleSaveRename}
            className="flex max-w-md items-center gap-2"
          >
            <Input
              value={draftName}
              onChange={(e) => setDraftName(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  setEditing(false);
                  setDraftName(bulb.name);
                }
              }}
              aria-label="Bulb name"
              autoFocus
              disabled={busy}
            />
            <Button
              type="submit"
              size="icon"
              disabled={busy || draftName.trim().length === 0}
              aria-label="Save name"
            >
              <Check className="h-4 w-4" />
            </Button>
            <Button
              variant="ghost"
              size="icon"
              disabled={busy}
              aria-label="Cancel rename"
              onClick={() => {
                setEditing(false);
                setDraftName(bulb.name);
              }}
            >
              <X className="h-4 w-4" />
            </Button>
          </form>
        ) : (
          <div className="flex items-center gap-2">
            <h2 className="truncate text-2xl font-semibold tracking-tight text-foreground">
              {bulb.name}
            </h2>
            <Button
              variant="ghost"
              size="icon"
              disabled={busy}
              aria-label="Rename bulb"
              title="Rename bulb"
              onClick={() => {
                setDraftName(bulb.name);
                setEditing(true);
              }}
            >
              <Pencil className="h-4 w-4" />
            </Button>
          </div>
        )}

        <div className="mt-1.5 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
          {isOnline ? (
            <Badge variant="success">Online</Badge>
          ) : isOffline ? (
            <Badge variant="destructive">Offline</Badge>
          ) : (
            <Badge variant="secondary">Checking…</Badge>
          )}
          <span aria-hidden="true">•</span>
          <span className="font-mono">{bulb.ip}</span>
          <span aria-hidden="true">•</span>
          <span className="font-mono">{formatMac(bulb.mac)}</span>
          {bulb.model && (
            <>
              <span aria-hidden="true">•</span>
              <Badge variant="secondary">{bulb.model}</Badge>
            </>
          )}
          {bulb.firmware && (
            <span className="text-muted-foreground/80">fw {bulb.firmware}</span>
          )}
          {isOnline && preview?.rssi !== undefined && (
            <SignalIcon rssi={preview.rssi} />
          )}
        </div>
      </div>

      <div className="flex items-center gap-3">
        <div
          className="flex items-center gap-2.5 rounded-xl border border-border bg-surface/70 px-3 py-1.5"
          title={
            isOffline
              ? "Bulb is offline"
              : !isOnline
                ? "Checking bulb reachability…"
                : undefined
          }
        >
          <span className="text-[11px] font-semibold tracking-wider text-muted-foreground uppercase">
            Power
          </span>
          <Switch
            checked={bulb.enabled}
            disabled={powerDisabled}
            aria-label={`Toggle power for ${bulb.name}`}
            onCheckedChange={(checked) => void onTogglePower(checked)}
          />
        </div>

        {confirmForget ? (
          <div className="flex items-center gap-1.5">
            <Button
              variant="destructive"
              size="sm"
              disabled={busy}
              onClick={() => void onForget()}
            >
              Forget
            </Button>
            <Button
              variant="ghost"
              size="sm"
              disabled={busy}
              onClick={() => setConfirmForget(false)}
            >
              Cancel
            </Button>
          </div>
        ) : (
          <Button
            variant="ghost"
            size="icon"
            disabled={busy}
            aria-label="Forget bulb"
            title="Forget bulb"
            onClick={() => setConfirmForget(true)}
            className="hover:text-red-300"
          >
            <Trash2 className="h-4 w-4" />
          </Button>
        )}
      </div>
    </header>
  );
}
