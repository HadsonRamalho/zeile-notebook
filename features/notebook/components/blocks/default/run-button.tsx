import { Play, Square } from "lucide-react";
import { useTranslations } from "next-intl";
import { Loader } from "@/components/motion/loader";

interface RunButtonProps {
  isRunning: boolean;
  handleRun: () => void;
  isLoading: boolean;
  /** When given, the button stops the run while there is one. */
  onStop?: () => void;
}

export function RunButton({
  isRunning,
  handleRun,
  isLoading,
  onStop,
}: RunButtonProps) {
  const t = useTranslations("run_button");
  const canStop = isRunning && onStop !== undefined;
  const isBusy = (isRunning && !canStop) || isLoading;

  return (
    <button
      type="button"
      disabled={isBusy}
      onClick={canStop ? onStop : handleRun}
      className={`
      flex items-center gap-2 px-4 py-1.5 rounded-md text-xs font-bold transition-all print:hidden
      ${
        isBusy
          ? "bg-muted text-accent-violet cursor-not-allowed"
          : "bg-primary text-primary-foreground hover:bg-primary/90 active:scale-95"
      }`}
    >
      {canStop ? (
        <Square className="size-3.5 fill-current" />
      ) : isRunning ? (
        <Loader variant="spinner" size={14} />
      ) : (
        <Play className="size-3.5 fill-current" />
      )}
      {canStop ? t("stop") : isRunning ? t("running") : t("run")}
    </button>
  );
}
