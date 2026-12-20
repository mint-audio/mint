import { useEffect, useState } from "react";
import { useToast } from "@/components/ui/toast";

/** Copies an invite link or code and says so. */
export function useCopy(done = "Link copied") {
  const { showToast } = useToast();
  const [copied, setCopied] = useState(false);
  useEffect(() => { if (!copied) return; const timer = setTimeout(() => setCopied(false), 2000); return () => clearTimeout(timer); }, [copied]);
  return {
    copied,
    copy: async (text: string) => {
      try { await navigator.clipboard.writeText(text); setCopied(true); showToast(done, "success"); }
      catch { showToast("Couldn’t copy — select it and copy it yourself.", "error"); }
    },
  };
}
