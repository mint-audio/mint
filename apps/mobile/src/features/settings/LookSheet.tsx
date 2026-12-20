import { Switch } from "../../ui/switch";
import { LOOK } from "@mint/client/look";
import { useLook } from "../../hooks/useLook";
import { Sheet, SheetRow } from "../../ui/sheets";
import { colors, tint } from "../../ui/theme";

export function LookSheet({ close }: { close(): void }) {
  const { look, change } = useLook();
  return <Sheet close={close} title="Look">
    {LOOK.map(({ key, title, detail }) => {
      const flip = () => change({ [key]: !look[key] });
      return <SheetRow key={key} icon={null} label={title} detail={detail} onPress={flip}
        trailing={<Switch accessibilityLabel={title} value={look[key]} onValueChange={flip}
          trackColor={{ true: colors.mint, false: tint(0.2) }} thumbColor={colors.strong} />} />;
    })}
  </Sheet>;
}
