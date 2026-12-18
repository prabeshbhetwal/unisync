import { forwardRef, useId, type CSSProperties, type SVGProps } from "react";
import type { Icon as SolarSvgIcon } from "@solar-icons/react/lib/types";

import { MagnifierIcon as MagnifierLinear } from "@solar-icons/react/linear/magnifier";
import { MagnifierIcon as MagnifierBoldDuotone } from "@solar-icons/react/bold-duotone/magnifier";
import { SettingsIcon as SettingsLinear } from "@solar-icons/react/linear/settings";
import { SettingsIcon as SettingsBoldDuotone } from "@solar-icons/react/bold-duotone/settings";
import { PinIcon as PinLinear } from "@solar-icons/react/linear/pin";
import { PinIcon as PinBoldDuotone } from "@solar-icons/react/bold-duotone/pin";
import { TrashBinTrashIcon as TrashLinear } from "@solar-icons/react/linear/trash-bin-trash";
import { TrashBinTrashIcon as TrashBoldDuotone } from "@solar-icons/react/bold-duotone/trash-bin-trash";
import { CopyIcon as CopyLinear } from "@solar-icons/react/linear/copy";
import { CopyIcon as CopyBoldDuotone } from "@solar-icons/react/bold-duotone/copy";
import { CheckIcon as CheckLinear } from "@solar-icons/react/linear/check";
import { CheckIcon as CheckBoldDuotone } from "@solar-icons/react/bold-duotone/check";
import { CheckReadIcon as CheckDoubleLinear } from "@solar-icons/react/linear/check-read";
import { CheckReadIcon as CheckDoubleBoldDuotone } from "@solar-icons/react/bold-duotone/check-read";
import { ShieldIcon as ShieldLinear } from "@solar-icons/react/linear/shield";
import { ShieldIcon as ShieldBoldDuotone } from "@solar-icons/react/bold-duotone/shield";
import { ShieldCheckIcon as ShieldCheckLinear } from "@solar-icons/react/linear/shield-check";
import { ShieldCheckIcon as ShieldCheckBoldDuotone } from "@solar-icons/react/bold-duotone/shield-check";
import { ShieldWarningIcon as ShieldWarningLinear } from "@solar-icons/react/linear/shield-warning";
import { ShieldWarningIcon as ShieldWarningBoldDuotone } from "@solar-icons/react/bold-duotone/shield-warning";
import { ShieldKeyholeIcon as ShieldKeyholeLinear } from "@solar-icons/react/linear/shield-keyhole";
import { ShieldKeyholeIcon as ShieldKeyholeBoldDuotone } from "@solar-icons/react/bold-duotone/shield-keyhole";
import { LockKeyholeIcon as LockLinear } from "@solar-icons/react/linear/lock-keyhole";
import { LockKeyholeIcon as LockBoldDuotone } from "@solar-icons/react/bold-duotone/lock-keyhole";
import { LockKeyholeUnlockedIcon as UnlockLinear } from "@solar-icons/react/linear/lock-keyhole-unlocked";
import { LockKeyholeUnlockedIcon as UnlockBoldDuotone } from "@solar-icons/react/bold-duotone/lock-keyhole-unlocked";
import { EyeIcon as EyeLinear } from "@solar-icons/react/linear/eye";
import { EyeIcon as EyeBoldDuotone } from "@solar-icons/react/bold-duotone/eye";
import { EyeClosedIcon as EyeOffLinear } from "@solar-icons/react/linear/eye-closed";
import { EyeClosedIcon as EyeOffBoldDuotone } from "@solar-icons/react/bold-duotone/eye-closed";
import { UsersGroupRoundedIcon as UsersGroupLinear } from "@solar-icons/react/linear/users-group-rounded";
import { UsersGroupRoundedIcon as UsersGroupBoldDuotone } from "@solar-icons/react/bold-duotone/users-group-rounded";
import { UserIcon as UserLinear } from "@solar-icons/react/linear/user";
import { UserIcon as UserBoldDuotone } from "@solar-icons/react/bold-duotone/user";
import { AddIcon as PlusLinear } from "@solar-icons/react/linear/add";
import { AddIcon as PlusBoldDuotone } from "@solar-icons/react/bold-duotone/add";
import { MinusIcon as MinusLinear } from "@solar-icons/react/linear/minus";
import { MinusIcon as MinusBoldDuotone } from "@solar-icons/react/bold-duotone/minus";
import { CloseIcon as CloseLinear } from "@solar-icons/react/linear/close";
import { CloseIcon as CloseBoldDuotone } from "@solar-icons/react/bold-duotone/close";
import { CloseCircleIcon as CloseCircleLinear } from "@solar-icons/react/linear/close-circle";
import { CloseCircleIcon as CloseCircleBoldDuotone } from "@solar-icons/react/bold-duotone/close-circle";
import { CheckCircleIcon as CheckCircleLinear } from "@solar-icons/react/linear/check-circle";
import { CheckCircleIcon as CheckCircleBoldDuotone } from "@solar-icons/react/bold-duotone/check-circle";
import { AltArrowDownIcon as ChevronDownLinear } from "@solar-icons/react/linear/alt-arrow-down";
import { AltArrowDownIcon as ChevronDownBoldDuotone } from "@solar-icons/react/bold-duotone/alt-arrow-down";
import { AltArrowRightIcon as ChevronRightLinear } from "@solar-icons/react/linear/alt-arrow-right";
import { AltArrowRightIcon as ChevronRightBoldDuotone } from "@solar-icons/react/bold-duotone/alt-arrow-right";
import { AltArrowLeftIcon as ChevronLeftLinear } from "@solar-icons/react/linear/alt-arrow-left";
import { AltArrowLeftIcon as ChevronLeftBoldDuotone } from "@solar-icons/react/bold-duotone/alt-arrow-left";
import { AltArrowUpIcon as ChevronUpLinear } from "@solar-icons/react/linear/alt-arrow-up";
import { AltArrowUpIcon as ChevronUpBoldDuotone } from "@solar-icons/react/bold-duotone/alt-arrow-up";
import { ArrowRightUpIcon as ArrowUpRightLinear } from "@solar-icons/react/linear/arrow-right-up";
import { ArrowRightUpIcon as ArrowUpRightBoldDuotone } from "@solar-icons/react/bold-duotone/arrow-right-up";
import { ArrowRightIcon as ArrowRightLinear } from "@solar-icons/react/linear/arrow-right";
import { ArrowRightIcon as ArrowRightBoldDuotone } from "@solar-icons/react/bold-duotone/arrow-right";
import { ArrowLeftIcon as ArrowLeftLinear } from "@solar-icons/react/linear/arrow-left";
import { ArrowLeftIcon as ArrowLeftBoldDuotone } from "@solar-icons/react/bold-duotone/arrow-left";
import { FilterIcon as FilterLinear } from "@solar-icons/react/linear/filter";
import { FilterIcon as FilterBoldDuotone } from "@solar-icons/react/bold-duotone/filter";
import { PlaneIcon as SendLinear } from "@solar-icons/react/linear/plane";
import { PlaneIcon as SendBoldDuotone } from "@solar-icons/react/bold-duotone/plane";
import { UploadMinimalisticIcon as UploadLinear } from "@solar-icons/react/linear/upload-minimalistic";
import { UploadMinimalisticIcon as UploadBoldDuotone } from "@solar-icons/react/bold-duotone/upload-minimalistic";
import { DownloadMinimalisticIcon as DownloadLinear } from "@solar-icons/react/linear/download-minimalistic";
import { DownloadMinimalisticIcon as DownloadBoldDuotone } from "@solar-icons/react/bold-duotone/download-minimalistic";
import { SquareTopDownIcon as ExternalLinkLinear } from "@solar-icons/react/linear/square-top-down";
import { SquareTopDownIcon as ExternalLinkBoldDuotone } from "@solar-icons/react/bold-duotone/square-top-down";
import { RefreshIcon as RefreshLinear } from "@solar-icons/react/linear/refresh";
import { RefreshIcon as RefreshBoldDuotone } from "@solar-icons/react/bold-duotone/refresh";
import { ClockCircleIcon as ClockLinear } from "@solar-icons/react/linear/clock-circle";
import { ClockCircleIcon as ClockBoldDuotone } from "@solar-icons/react/bold-duotone/clock-circle";
import { LayersIcon as LayersLinear } from "@solar-icons/react/linear/layers";
import { LayersIcon as LayersBoldDuotone } from "@solar-icons/react/bold-duotone/layers";
import { ChecklistMinimalisticIcon as ListCheckLinear } from "@solar-icons/react/linear/checklist-minimalistic";
import { ChecklistMinimalisticIcon as ListCheckBoldDuotone } from "@solar-icons/react/bold-duotone/checklist-minimalistic";
import { TransferHorizontalIcon as SwapLinear } from "@solar-icons/react/linear/transfer-horizontal";
import { TransferHorizontalIcon as SwapBoldDuotone } from "@solar-icons/react/bold-duotone/transfer-horizontal";
import { StarsMinimalisticIcon as SparklesLinear } from "@solar-icons/react/linear/stars-minimalistic";
import { StarsMinimalisticIcon as SparklesBoldDuotone } from "@solar-icons/react/bold-duotone/stars-minimalistic";
import { QrCodeIcon as QrCodeLinear } from "@solar-icons/react/linear/qr-code";
import { QrCodeIcon as QrCodeBoldDuotone } from "@solar-icons/react/bold-duotone/qr-code";
import { WiFiIcon as WifiLinear } from "@solar-icons/react/linear/wi-fi";
import { WiFiIcon as WifiBoldDuotone } from "@solar-icons/react/bold-duotone/wi-fi";
import { BellIcon as BellLinear } from "@solar-icons/react/linear/bell";
import { BellIcon as BellBoldDuotone } from "@solar-icons/react/bold-duotone/bell";
import { BellOffIcon as BellOffLinear } from "@solar-icons/react/linear/bell-off";
import { BellOffIcon as BellOffBoldDuotone } from "@solar-icons/react/bold-duotone/bell-off";
import { Tuning2Icon as SlidersLinear } from "@solar-icons/react/linear/tuning-2";
import { Tuning2Icon as SlidersBoldDuotone } from "@solar-icons/react/bold-duotone/tuning-2";
import { FolderIcon as FolderLinear } from "@solar-icons/react/linear/folder";
import { FolderIcon as FolderBoldDuotone } from "@solar-icons/react/bold-duotone/folder";
import { CodeSquareIcon as CodeLinear } from "@solar-icons/react/linear/code-square";
import { CodeSquareIcon as CodeBoldDuotone } from "@solar-icons/react/bold-duotone/code-square";
import { GalleryIcon as ImageLinear } from "@solar-icons/react/linear/gallery";
import { GalleryIcon as ImageBoldDuotone } from "@solar-icons/react/bold-duotone/gallery";
import { LinkMinimalisticIcon as LinkLinear } from "@solar-icons/react/linear/link-minimalistic";
import { LinkMinimalisticIcon as LinkBoldDuotone } from "@solar-icons/react/bold-duotone/link-minimalistic";
import { FileTextIcon as FileLinear } from "@solar-icons/react/linear/file-text";
import { FileTextIcon as FileBoldDuotone } from "@solar-icons/react/bold-duotone/file-text";
import { DocumentTextIcon as DocumentTextLinear } from "@solar-icons/react/linear/document-text";
import { DocumentTextIcon as DocumentTextBoldDuotone } from "@solar-icons/react/bold-duotone/document-text";
import { PaletteIcon as PaletteLinear } from "@solar-icons/react/linear/palette";
import { PaletteIcon as PaletteBoldDuotone } from "@solar-icons/react/bold-duotone/palette";
import { UndoLeftIcon as UndoLinear } from "@solar-icons/react/linear/undo-left";
import { UndoLeftIcon as UndoBoldDuotone } from "@solar-icons/react/bold-duotone/undo-left";
import { PlayIcon as PlayLinear } from "@solar-icons/react/linear/play";
import { PlayIcon as PlayBoldDuotone } from "@solar-icons/react/bold-duotone/play";
import { PauseIcon as PauseLinear } from "@solar-icons/react/linear/pause";
import { PauseIcon as PauseBoldDuotone } from "@solar-icons/react/bold-duotone/pause";
import { Pen2Icon as EditLinear } from "@solar-icons/react/linear/pen-2";
import { Pen2Icon as EditBoldDuotone } from "@solar-icons/react/bold-duotone/pen-2";
import { Sun2Icon as SunLinear } from "@solar-icons/react/linear/sun-2";
import { Sun2Icon as SunBoldDuotone } from "@solar-icons/react/bold-duotone/sun-2";
import { MoonIcon as MoonLinear } from "@solar-icons/react/linear/moon";
import { MoonIcon as MoonBoldDuotone } from "@solar-icons/react/bold-duotone/moon";
import { MonitorIcon as MonitorLinear } from "@solar-icons/react/linear/monitor";
import { MonitorIcon as MonitorBoldDuotone } from "@solar-icons/react/bold-duotone/monitor";
import { LaptopIcon as LaptopLinear } from "@solar-icons/react/linear/laptop";
import { LaptopIcon as LaptopBoldDuotone } from "@solar-icons/react/bold-duotone/laptop";
import { Smartphone2Icon as SmartphoneLinear } from "@solar-icons/react/linear/smartphone-2";
import { Smartphone2Icon as SmartphoneBoldDuotone } from "@solar-icons/react/bold-duotone/smartphone-2";
import { TabletIcon as TabletLinear } from "@solar-icons/react/linear/tablet";
import { TabletIcon as TabletBoldDuotone } from "@solar-icons/react/bold-duotone/tablet";
import { GlobalIcon as GlobeLinear } from "@solar-icons/react/linear/global";
import { GlobalIcon as GlobeBoldDuotone } from "@solar-icons/react/bold-duotone/global";
import { ServerMinimalisticIcon as ServerLinear } from "@solar-icons/react/linear/server-minimalistic";
import { ServerMinimalisticIcon as ServerBoldDuotone } from "@solar-icons/react/bold-duotone/server-minimalistic";
import { TagIcon as TagLinear } from "@solar-icons/react/linear/tag";
import { TagIcon as TagBoldDuotone } from "@solar-icons/react/bold-duotone/tag";
import { InfoCircleIcon as InfoLinear } from "@solar-icons/react/linear/info-circle";
import { InfoCircleIcon as InfoBoldDuotone } from "@solar-icons/react/bold-duotone/info-circle";
import { DangerTriangleIcon as AlertTriangleLinear } from "@solar-icons/react/linear/danger-triangle";
import { DangerTriangleIcon as AlertTriangleBoldDuotone } from "@solar-icons/react/bold-duotone/danger-triangle";
import { GripVerticalIcon as GripLinear } from "@solar-icons/react/linear/grip-vertical";
import { GripVerticalIcon as GripBoldDuotone } from "@solar-icons/react/bold-duotone/grip-vertical";
import { ProgrammingIcon as TerminalLinear } from "@solar-icons/react/linear/programming";
import { ProgrammingIcon as TerminalBoldDuotone } from "@solar-icons/react/bold-duotone/programming";
import { KeyMinimalisticIcon as KeyLinear } from "@solar-icons/react/linear/key-minimalistic";
import { KeyMinimalisticIcon as KeyBoldDuotone } from "@solar-icons/react/bold-duotone/key-minimalistic";
import { PlugCircleIcon as PlugLinear } from "@solar-icons/react/linear/plug-circle";
import { PlugCircleIcon as PlugBoldDuotone } from "@solar-icons/react/bold-duotone/plug-circle";
import { SsdRoundIcon as HardDriveLinear } from "@solar-icons/react/linear/ssd-round";
import { SsdRoundIcon as HardDriveBoldDuotone } from "@solar-icons/react/bold-duotone/ssd-round";
import { LetterIcon as MailLinear } from "@solar-icons/react/linear/letter";
import { LetterIcon as MailBoldDuotone } from "@solar-icons/react/bold-duotone/letter";
import { CaseMinimalisticIcon as BriefcaseLinear } from "@solar-icons/react/linear/case-minimalistic";
import { CaseMinimalisticIcon as BriefcaseBoldDuotone } from "@solar-icons/react/bold-duotone/case-minimalistic";
import { MaximizeIcon as MaximizeLinear } from "@solar-icons/react/linear/maximize";
import { MaximizeIcon as MaximizeBoldDuotone } from "@solar-icons/react/bold-duotone/maximize";
import { MinimizeIcon as MinimizeLinear } from "@solar-icons/react/linear/minimize";
import { MinimizeIcon as MinimizeBoldDuotone } from "@solar-icons/react/bold-duotone/minimize";
import { MenuDotsIcon as MoreHorizontalLinear } from "@solar-icons/react/linear/menu-dots";
import { MenuDotsIcon as MoreHorizontalBoldDuotone } from "@solar-icons/react/bold-duotone/menu-dots";
import { MenuDotsVerticalIcon as MoreVerticalLinear } from "@solar-icons/react/linear/menu-dots-vertical";
import { MenuDotsVerticalIcon as MoreVerticalBoldDuotone } from "@solar-icons/react/bold-duotone/menu-dots-vertical";
import { ArchiveIcon as ArchiveLinear } from "@solar-icons/react/linear/archive";
import { ArchiveIcon as ArchiveBoldDuotone } from "@solar-icons/react/bold-duotone/archive";
import { KeyboardIcon as KeyboardLinear } from "@solar-icons/react/linear/keyboard";
import { KeyboardIcon as KeyboardBoldDuotone } from "@solar-icons/react/bold-duotone/keyboard";
import { ClipboardTextIcon as ClipboardLinear } from "@solar-icons/react/linear/clipboard-text";
import { ClipboardTextIcon as ClipboardBoldDuotone } from "@solar-icons/react/bold-duotone/clipboard-text";
import { BoltIcon as BoltLinear } from "@solar-icons/react/linear/bolt";
import { BoltIcon as BoltBoldDuotone } from "@solar-icons/react/bold-duotone/bolt";
import { Radar2Icon as RadarLinear } from "@solar-icons/react/linear/radar-2";
import { Radar2Icon as RadarBoldDuotone } from "@solar-icons/react/bold-duotone/radar-2";
import { StarIcon as StarLinear } from "@solar-icons/react/linear/star";
import { StarIcon as StarBoldDuotone } from "@solar-icons/react/bold-duotone/star";
import { InboxIcon as InboxLinear } from "@solar-icons/react/linear/inbox";
import { InboxIcon as InboxBoldDuotone } from "@solar-icons/react/bold-duotone/inbox";
import { ScreenShareIcon as ScreenShareLinear } from "@solar-icons/react/linear/screen-share";
import { ScreenShareIcon as ScreenShareBoldDuotone } from "@solar-icons/react/bold-duotone/screen-share";
import { DatabaseIcon as DatabaseLinear } from "@solar-icons/react/linear/database";
import { DatabaseIcon as DatabaseBoldDuotone } from "@solar-icons/react/bold-duotone/database";
import { CloudStorageIcon as CloudLinear } from "@solar-icons/react/linear/cloud-storage";
import { CloudStorageIcon as CloudBoldDuotone } from "@solar-icons/react/bold-duotone/cloud-storage";
import { ScannerIcon as ScannerLinear } from "@solar-icons/react/linear/scanner";
import { ScannerIcon as ScannerBoldDuotone } from "@solar-icons/react/bold-duotone/scanner";
import { CommandIcon as CommandLinear } from "@solar-icons/react/linear/command";
import { CommandIcon as CommandBoldDuotone } from "@solar-icons/react/bold-duotone/command";
import { PaperclipIcon as PaperclipLinear } from "@solar-icons/react/linear/paperclip";
import { PaperclipIcon as PaperclipBoldDuotone } from "@solar-icons/react/bold-duotone/paperclip";
import { Logout2Icon as LogoutLinear } from "@solar-icons/react/linear/logout-2";
import { Logout2Icon as LogoutBoldDuotone } from "@solar-icons/react/bold-duotone/logout-2";
import { ForbiddenCircleIcon as ForbiddenLinear } from "@solar-icons/react/linear/forbidden-circle";
import { ForbiddenCircleIcon as ForbiddenBoldDuotone } from "@solar-icons/react/bold-duotone/forbidden-circle";
import { CropMinimalisticIcon as CropLinear } from "@solar-icons/react/linear/crop-minimalistic";
import { CropMinimalisticIcon as CropBoldDuotone } from "@solar-icons/react/bold-duotone/crop-minimalistic";
import { HandGrabIcon as HandLinear } from "@solar-icons/react/linear/hand-grab";
import { HandGrabIcon as HandBoldDuotone } from "@solar-icons/react/bold-duotone/hand-grab";
import { MagnifierZoomInIcon as ZoomInLinear } from "@solar-icons/react/linear/magnifier-zoom-in";
import { MagnifierZoomInIcon as ZoomInBoldDuotone } from "@solar-icons/react/bold-duotone/magnifier-zoom-in";
import { MagnifierZoomOutIcon as ZoomOutLinear } from "@solar-icons/react/linear/magnifier-zoom-out";
import { MagnifierZoomOutIcon as ZoomOutBoldDuotone } from "@solar-icons/react/bold-duotone/magnifier-zoom-out";

export type SolarRegisterWeight = "Linear" | "BoldDuotone";

export interface SolarIconProps extends Omit<SVGProps<SVGSVGElement>, "color" | "ref"> {
  size?: number | string;
  color?: string;
  /** Explicit Solar Two-Register weight. Overrides `active` when provided. */
  weight?: SolarRegisterWeight;
  /** Convenience switch: `false` = resting Linear (1.75px stroke), `true` = active/hero BoldDuotone. */
  active?: boolean;
  /** Stroke width for resting Linear register (defaults to 1.75). */
  strokeWidth?: number | string;
  /** Secondary tint for BoldDuotone register. */
  secondaryColor?: string;
  /** Secondary opacity for BoldDuotone register (defaults to CSS --solar-secondary-opacity: 0.38 Dark / 0.30 Light). */
  secondaryOpacity?: number;
  /** Accessible `<title>` text inside the SVG. */
  alt?: string;
}

export type SolarIconComponent = React.ForwardRefExoticComponent<
  SolarIconProps & React.RefAttributes<SVGSVGElement>
>;

function createTwoRegisterIcon(
  displayName: string,
  LinearComp: SolarSvgIcon,
  BoldDuotoneComp: SolarSvgIcon,
): SolarIconComponent {
  const Wrapped = forwardRef<SVGSVGElement, SolarIconProps>(
    (
      {
        size = 15,
        color,
        weight,
        active = false,
        strokeWidth = 1.75,
        secondaryColor,
        secondaryOpacity,
        className,
        ...rest
      },
      ref,
    ) => {
      const resolvedWeight: SolarRegisterWeight = weight ?? (active ? "BoldDuotone" : "Linear");
      if (resolvedWeight === "BoldDuotone") {
        return (
          <BoldDuotoneComp
            ref={ref}
            size={size}
            color={color}
            secondaryColor={secondaryColor}
            secondaryOpacity={secondaryOpacity}
            className={className ? `aether-icon aether-icon-duotone ${className}` : "aether-icon aether-icon-duotone"}
            {...rest}
          />
        );
      }
      return (
        <LinearComp
          ref={ref}
          size={size}
          color={color}
          strokeWidth={strokeWidth}
          className={className ? `aether-icon aether-icon-linear ${className}` : "aether-icon aether-icon-linear"}
          {...rest}
        />
      );
    },
  );
  Wrapped.displayName = displayName;
  return Wrapped;
}

/* =============================================================================
   SOLAR TWO-REGISTER NAMED ICON EXPORTS (PURE SOLAR KIT, ZERO EMOJIS)
   ============================================================================= */

export const SearchIcon = createTwoRegisterIcon("SearchIcon", MagnifierLinear, MagnifierBoldDuotone);
export const SettingsIcon = createTwoRegisterIcon("SettingsIcon", SettingsLinear, SettingsBoldDuotone);
export const PinIcon = createTwoRegisterIcon("PinIcon", PinLinear, PinBoldDuotone);
export const TrashIcon = createTwoRegisterIcon("TrashIcon", TrashLinear, TrashBoldDuotone);
export const CopyIcon = createTwoRegisterIcon("CopyIcon", CopyLinear, CopyBoldDuotone);
export const CheckIcon = createTwoRegisterIcon("CheckIcon", CheckLinear, CheckBoldDuotone);
export const CheckDoubleIcon = createTwoRegisterIcon("CheckDoubleIcon", CheckDoubleLinear, CheckDoubleBoldDuotone);
export const ShieldIcon = createTwoRegisterIcon("ShieldIcon", ShieldLinear, ShieldBoldDuotone);
export const ShieldCheckIcon = createTwoRegisterIcon("ShieldCheckIcon", ShieldCheckLinear, ShieldCheckBoldDuotone);
export const ShieldWarningIcon = createTwoRegisterIcon("ShieldWarningIcon", ShieldWarningLinear, ShieldWarningBoldDuotone);
export const ShieldKeyholeIcon = createTwoRegisterIcon("ShieldKeyholeIcon", ShieldKeyholeLinear, ShieldKeyholeBoldDuotone);
export const LockIcon = createTwoRegisterIcon("LockIcon", LockLinear, LockBoldDuotone);
export const UnlockIcon = createTwoRegisterIcon("UnlockIcon", UnlockLinear, UnlockBoldDuotone);
export const EyeIcon = createTwoRegisterIcon("EyeIcon", EyeLinear, EyeBoldDuotone);
export const EyeOffIcon = createTwoRegisterIcon("EyeOffIcon", EyeOffLinear, EyeOffBoldDuotone);
export const UsersGroupIcon = createTwoRegisterIcon("UsersGroupIcon", UsersGroupLinear, UsersGroupBoldDuotone);
export const UserIcon = createTwoRegisterIcon("UserIcon", UserLinear, UserBoldDuotone);
export const PlusIcon = createTwoRegisterIcon("PlusIcon", PlusLinear, PlusBoldDuotone);
export const MinusIcon = createTwoRegisterIcon("MinusIcon", MinusLinear, MinusBoldDuotone);
export const CloseIcon = createTwoRegisterIcon("CloseIcon", CloseLinear, CloseBoldDuotone);
export const CloseCircleIcon = createTwoRegisterIcon("CloseCircleIcon", CloseCircleLinear, CloseCircleBoldDuotone);
export const CheckCircleIcon = createTwoRegisterIcon("CheckCircleIcon", CheckCircleLinear, CheckCircleBoldDuotone);
export const ChevronDownIcon = createTwoRegisterIcon("ChevronDownIcon", ChevronDownLinear, ChevronDownBoldDuotone);
export const ChevronRightIcon = createTwoRegisterIcon("ChevronRightIcon", ChevronRightLinear, ChevronRightBoldDuotone);
export const ChevronLeftIcon = createTwoRegisterIcon("ChevronLeftIcon", ChevronLeftLinear, ChevronLeftBoldDuotone);
export const ChevronUpIcon = createTwoRegisterIcon("ChevronUpIcon", ChevronUpLinear, ChevronUpBoldDuotone);
export const ArrowUpRightIcon = createTwoRegisterIcon("ArrowUpRightIcon", ArrowUpRightLinear, ArrowUpRightBoldDuotone);
export const ArrowRightIcon = createTwoRegisterIcon("ArrowRightIcon", ArrowRightLinear, ArrowRightBoldDuotone);
export const ArrowLeftIcon = createTwoRegisterIcon("ArrowLeftIcon", ArrowLeftLinear, ArrowLeftBoldDuotone);
export const FilterIcon = createTwoRegisterIcon("FilterIcon", FilterLinear, FilterBoldDuotone);
export const SendIcon = createTwoRegisterIcon("SendIcon", SendLinear, SendBoldDuotone);
export const UploadIcon = createTwoRegisterIcon("UploadIcon", UploadLinear, UploadBoldDuotone);
export const DownloadIcon = createTwoRegisterIcon("DownloadIcon", DownloadLinear, DownloadBoldDuotone);
export const ExternalLinkIcon = createTwoRegisterIcon("ExternalLinkIcon", ExternalLinkLinear, ExternalLinkBoldDuotone);
export const RefreshIcon = createTwoRegisterIcon("RefreshIcon", RefreshLinear, RefreshBoldDuotone);
export const ClockIcon = createTwoRegisterIcon("ClockIcon", ClockLinear, ClockBoldDuotone);
export const LayersIcon = createTwoRegisterIcon("LayersIcon", LayersLinear, LayersBoldDuotone);
export const ListCheckIcon = createTwoRegisterIcon("ListCheckIcon", ListCheckLinear, ListCheckBoldDuotone);
export const SwapIcon = createTwoRegisterIcon("SwapIcon", SwapLinear, SwapBoldDuotone);
export const SparklesIcon = createTwoRegisterIcon("SparklesIcon", SparklesLinear, SparklesBoldDuotone);
export const QrCodeIcon = createTwoRegisterIcon("QrCodeIcon", QrCodeLinear, QrCodeBoldDuotone);
export const WifiIcon = createTwoRegisterIcon("WifiIcon", WifiLinear, WifiBoldDuotone);
export const BellIcon = createTwoRegisterIcon("BellIcon", BellLinear, BellBoldDuotone);
export const BellOffIcon = createTwoRegisterIcon("BellOffIcon", BellOffLinear, BellOffBoldDuotone);
export const SlidersIcon = createTwoRegisterIcon("SlidersIcon", SlidersLinear, SlidersBoldDuotone);
export const FolderIcon = createTwoRegisterIcon("FolderIcon", FolderLinear, FolderBoldDuotone);
export const CodeIcon = createTwoRegisterIcon("CodeIcon", CodeLinear, CodeBoldDuotone);
export const ImageIcon = createTwoRegisterIcon("ImageIcon", ImageLinear, ImageBoldDuotone);
export const LinkIcon = createTwoRegisterIcon("LinkIcon", LinkLinear, LinkBoldDuotone);
export const FileIcon = createTwoRegisterIcon("FileIcon", FileLinear, FileBoldDuotone);
export const DocumentTextIcon = createTwoRegisterIcon("DocumentTextIcon", DocumentTextLinear, DocumentTextBoldDuotone);
export const PaletteIcon = createTwoRegisterIcon("PaletteIcon", PaletteLinear, PaletteBoldDuotone);
export const UndoIcon = createTwoRegisterIcon("UndoIcon", UndoLinear, UndoBoldDuotone);
export const PlayIcon = createTwoRegisterIcon("PlayIcon", PlayLinear, PlayBoldDuotone);
export const PauseIcon = createTwoRegisterIcon("PauseIcon", PauseLinear, PauseBoldDuotone);
export const EditIcon = createTwoRegisterIcon("EditIcon", EditLinear, EditBoldDuotone);
export const SunIcon = createTwoRegisterIcon("SunIcon", SunLinear, SunBoldDuotone);
export const MoonIcon = createTwoRegisterIcon("MoonIcon", MoonLinear, MoonBoldDuotone);
export const MonitorIcon = createTwoRegisterIcon("MonitorIcon", MonitorLinear, MonitorBoldDuotone);
export const LaptopIcon = createTwoRegisterIcon("LaptopIcon", LaptopLinear, LaptopBoldDuotone);
export const SmartphoneIcon = createTwoRegisterIcon("SmartphoneIcon", SmartphoneLinear, SmartphoneBoldDuotone);
export const TabletIcon = createTwoRegisterIcon("TabletIcon", TabletLinear, TabletBoldDuotone);
export const GlobeIcon = createTwoRegisterIcon("GlobeIcon", GlobeLinear, GlobeBoldDuotone);
export const ServerIcon = createTwoRegisterIcon("ServerIcon", ServerLinear, ServerBoldDuotone);
export const TagIcon = createTwoRegisterIcon("TagIcon", TagLinear, TagBoldDuotone);
export const InfoIcon = createTwoRegisterIcon("InfoIcon", InfoLinear, InfoBoldDuotone);
export const AlertTriangleIcon = createTwoRegisterIcon("AlertTriangleIcon", AlertTriangleLinear, AlertTriangleBoldDuotone);
export const GripIcon = createTwoRegisterIcon("GripIcon", GripLinear, GripBoldDuotone);
export const TerminalIcon = createTwoRegisterIcon("TerminalIcon", TerminalLinear, TerminalBoldDuotone);
export const KeyIcon = createTwoRegisterIcon("KeyIcon", KeyLinear, KeyBoldDuotone);
export const PlugIcon = createTwoRegisterIcon("PlugIcon", PlugLinear, PlugBoldDuotone);
export const HardDriveIcon = createTwoRegisterIcon("HardDriveIcon", HardDriveLinear, HardDriveBoldDuotone);
export const MailIcon = createTwoRegisterIcon("MailIcon", MailLinear, MailBoldDuotone);
export const BriefcaseIcon = createTwoRegisterIcon("BriefcaseIcon", BriefcaseLinear, BriefcaseBoldDuotone);
export const MaximizeIcon = createTwoRegisterIcon("MaximizeIcon", MaximizeLinear, MaximizeBoldDuotone);
export const MinimizeIcon = createTwoRegisterIcon("MinimizeIcon", MinimizeLinear, MinimizeBoldDuotone);
export const MoreHorizontalIcon = createTwoRegisterIcon("MoreHorizontalIcon", MoreHorizontalLinear, MoreHorizontalBoldDuotone);
export const MoreVerticalIcon = createTwoRegisterIcon("MoreVerticalIcon", MoreVerticalLinear, MoreVerticalBoldDuotone);
export const ArchiveIcon = createTwoRegisterIcon("ArchiveIcon", ArchiveLinear, ArchiveBoldDuotone);
export const KeyboardIcon = createTwoRegisterIcon("KeyboardIcon", KeyboardLinear, KeyboardBoldDuotone);
export const ClipboardIcon = createTwoRegisterIcon("ClipboardIcon", ClipboardLinear, ClipboardBoldDuotone);
export const BoltIcon = createTwoRegisterIcon("BoltIcon", BoltLinear, BoltBoldDuotone);
export const RadarIcon = createTwoRegisterIcon("RadarIcon", RadarLinear, RadarBoldDuotone);
export const StarIcon = createTwoRegisterIcon("StarIcon", StarLinear, StarBoldDuotone);
export const InboxIcon = createTwoRegisterIcon("InboxIcon", InboxLinear, InboxBoldDuotone);
export const ScreenShareIcon = createTwoRegisterIcon("ScreenShareIcon", ScreenShareLinear, ScreenShareBoldDuotone);
export const DatabaseIcon = createTwoRegisterIcon("DatabaseIcon", DatabaseLinear, DatabaseBoldDuotone);
export const CloudIcon = createTwoRegisterIcon("CloudIcon", CloudLinear, CloudBoldDuotone);
export const ScannerIcon = createTwoRegisterIcon("ScannerIcon", ScannerLinear, ScannerBoldDuotone);
export const CommandIcon = createTwoRegisterIcon("CommandIcon", CommandLinear, CommandBoldDuotone);
export const PaperclipIcon = createTwoRegisterIcon("PaperclipIcon", PaperclipLinear, PaperclipBoldDuotone);
export const LogoutIcon = createTwoRegisterIcon("LogoutIcon", LogoutLinear, LogoutBoldDuotone);
export const ForbiddenIcon = createTwoRegisterIcon("ForbiddenIcon", ForbiddenLinear, ForbiddenBoldDuotone);
export const CropIcon = createTwoRegisterIcon("CropIcon", CropLinear, CropBoldDuotone);
export const HandIcon = createTwoRegisterIcon("HandIcon", HandLinear, HandBoldDuotone);
export const ZoomInIcon = createTwoRegisterIcon("ZoomInIcon", ZoomInLinear, ZoomInBoldDuotone);
export const ZoomOutIcon = createTwoRegisterIcon("ZoomOutIcon", ZoomOutLinear, ZoomOutBoldDuotone);

/* =============================================================================
   DOMAIN-SPECIFIC WRAPPERS (CD-13 & CD-16 TWO-REGISTER HARDWARE / CONTENT / MARKS)
   ============================================================================= */

export interface PlatformIconProps extends SolarIconProps {
  platform: string;
  chassis?: "laptop" | "desktop" | "tablet" | "phone";
}

export function PlatformIcon({
  platform,
  chassis,
  active = false,
  size = 14,
  color,
  className,
  ...rest
}: PlatformIconProps) {
  const norm = (platform || "").trim().toLowerCase();

  if (chassis === "tablet" || norm.includes("ipad") || norm.includes("tablet")) {
    return <TabletIcon active={active} size={size} color={color} className={className} {...rest} />;
  }
  if (chassis === "phone" || norm.includes("ios") || norm.includes("iphone") || norm.includes("android") || norm.includes("phone") || norm.includes("mobile")) {
    return <SmartphoneIcon active={active} size={size} color={color} className={className} {...rest} />;
  }
  if (chassis === "laptop" || norm.includes("mac") || norm.includes("darwin") || norm.includes("osx") || norm.includes("laptop") || norm.includes("book")) {
    return <LaptopIcon active={active} size={size} color={color} className={className} {...rest} />;
  }
  if (norm.includes("browser") || norm.includes("web") || norm.includes("chrome") || norm.includes("firefox") || norm.includes("extension")) {
    return <GlobeIcon active={active} size={size} color={color} className={className} {...rest} />;
  }
  if (norm.includes("headless") || norm.includes("server") || norm.includes("cli") || norm.includes("daemon")) {
    return <ServerIcon active={active} size={size} color={color} className={className} {...rest} />;
  }
  return <MonitorIcon active={active} size={size} color={color} className={className} {...rest} />;
}

export interface ContentKindIconProps extends SolarIconProps {
  kind: string;
}

export function ContentKindIcon({
  kind,
  active = false,
  size = 14,
  color,
  className,
  ...rest
}: ContentKindIconProps) {
  const norm = (kind || "").trim().toLowerCase();

  if (norm === "2fa" || norm === "otp" || norm === "code_2fa" || norm === "totp") {
    return <ShieldKeyholeIcon active={active} size={size} color={color} className={className} {...rest} />;
  }
  if (norm === "image" || norm === "screenshot" || norm === "png" || norm === "jpeg") {
    return <ImageIcon active={active} size={size} color={color} className={className} {...rest} />;
  }
  if (norm === "code" || norm === "jwt" || norm === "json" || norm === "snippet") {
    return <CodeIcon active={active} size={size} color={color} className={className} {...rest} />;
  }
  if (norm === "url" || norm === "link") {
    return <LinkIcon active={active} size={size} color={color} className={className} {...rest} />;
  }
  if (norm === "file" || norm === "pdf" || norm === "files" || norm === "bundle") {
    return <FileIcon active={active} size={size} color={color} className={className} {...rest} />;
  }
  if (norm === "color" || norm === "swatch" || norm === "hex") {
    return <PaletteIcon active={active} size={size} color={color} className={className} {...rest} />;
  }
  return <DocumentTextIcon active={active} size={size} color={color} className={className} {...rest} />;
}

export interface BrandPrismMarkProps extends Omit<SVGProps<SVGSVGElement>, "ref"> {
  size?: number;
}

/**
 * UniSync Aether v5.1 Prism Monolith Mark — Obsidian/Pearl specular bevel
 * framing the Emerald-Cyan refractive light core.
 */
export function BrandPrismMark({ size = 20, className, style, ...rest }: BrandPrismMarkProps) {
  const uid = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 32 32"
      fill="none"
      aria-hidden="true"
      className={className ? `brand-prism-mark ${className}` : "brand-prism-mark"}
      style={{ flexShrink: 0, display: "block", ...style }}
      {...rest}
    >
      <defs>
        <linearGradient id={`${uid}-rim`} x1="2" y1="2" x2="30" y2="30" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#E8EEF8" />
          <stop offset="35%" stopColor="#2FE39A" />
          <stop offset="70%" stopColor="#67E3F9" />
          <stop offset="100%" stopColor="#F5D5A6" />
        </linearGradient>
        <linearGradient id={`${uid}-core`} x1="10" y1="10" x2="22" y2="22" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#FFFFFF" />
          <stop offset="55%" stopColor="#2FE39A" />
          <stop offset="100%" stopColor="#67E3F9" />
        </linearGradient>
      </defs>
      <rect x="1" y="1" width="30" height="30" rx="9" fill={`url(#${uid}-rim)`} />
      <rect x="4" y="4" width="24" height="24" rx="6.5" fill="var(--void, #07090C)" />
      <path
        d="M16 9.2L22.8 16L16 22.8L9.2 16L16 9.2Z"
        fill={`url(#${uid}-core)`}
        fillOpacity="0.22"
        stroke={`url(#${uid}-core)`}
        strokeWidth="1.5"
      />
      <circle cx="16" cy="16" r="2.75" fill={`url(#${uid}-core)`} />
    </svg>
  );
}

export interface TeamDiamondMarkProps extends Omit<SVGProps<SVGSVGElement>, "color" | "ref"> {
  size?: number;
  color?: string;
}

/**
 * Invariant Aether Cyan ◆ Diamond Mark (CD-13 Plane 1 Team Circle Identity).
 * Defaults to CSS `--sig-cyan` and adapts automatically inside solid `.btn.cyan-pri`.
 */
export function TeamDiamondMark({ size = 10, color, className, style, ...rest }: TeamDiamondMarkProps) {
  const mergedStyle: CSSProperties = {
    flexShrink: 0,
    display: "inline-block",
    ...(color ? { color } : {}),
    ...style,
  };
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="currentColor"
      aria-hidden="true"
      className={className ? `team-diamond-mark ${className}` : "team-diamond-mark"}
      style={mergedStyle}
      {...rest}
    >
      <path d="M8 1.4L14.6 8L8 14.6L1.4 8Z" />
    </svg>
  );
}

export type SpaceGlyphScope = "personal" | "work" | "both";

export interface SpaceGlyphProps {
  space: SpaceGlyphScope;
  size?: number;
  variant?: "pip" | "icon";
  active?: boolean;
  className?: string;
}

/**
 * CD-16 Space Shape + Color Encoding (WCAG 1.4.1):
 * - personal: Signal Emerald circle ●
 * - work: Executive Cobalt square ■ (or Briefcase CaseMinimalistic in `variant="icon"`)
 * - both: Dual ●■ mark
 */
export function SpaceGlyph({
  space,
  size = 10,
  variant = "pip",
  active = false,
  className,
}: SpaceGlyphProps) {
  if (variant === "icon") {
    if (space === "work") {
      return (
        <BriefcaseIcon
          size={size}
          active={active}
          color="var(--sig-work)"
          className={className ? `space-glyph space-glyph-work ${className}` : "space-glyph space-glyph-work"}
        />
      );
    }
    if (space === "personal") {
      return (
        <UserIcon
          size={size}
          active={active}
          color="var(--sig-em)"
          className={className ? `space-glyph space-glyph-personal ${className}` : "space-glyph space-glyph-personal"}
        />
      );
    }
    return (
      <SwapIcon
        size={size}
        active={active}
        className={className ? `space-glyph space-glyph-both ${className}` : "space-glyph space-glyph-both"}
      />
    );
  }

  if (space === "personal") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 12 12"
        aria-hidden="true"
        className={className ? `space-glyph space-glyph-personal ${className}` : "space-glyph space-glyph-personal"}
        style={{ flexShrink: 0, display: "inline-block" }}
      >
        <circle cx="6" cy="6" r="4.2" fill="var(--sig-em)" />
      </svg>
    );
  }

  if (space === "work") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 12 12"
        aria-hidden="true"
        className={className ? `space-glyph space-glyph-work ${className}` : "space-glyph space-glyph-work"}
        style={{ flexShrink: 0, display: "inline-block" }}
      >
        <rect x="2" y="2" width="8" height="8" rx="2" fill="var(--sig-work)" />
      </svg>
    );
  }

  const dualWidth = Math.round(size * 1.75);
  return (
    <svg
      width={dualWidth}
      height={size}
      viewBox="0 0 21 12"
      aria-hidden="true"
      className={className ? `space-glyph space-glyph-both ${className}` : "space-glyph space-glyph-both"}
      style={{ flexShrink: 0, display: "inline-block" }}
    >
      <circle cx="5.2" cy="6" r="3.8" fill="var(--sig-em)" />
      <rect x="11.2" y="2.2" width="7.6" height="7.6" rx="1.8" fill="var(--sig-work)" />
    </svg>
  );
}
