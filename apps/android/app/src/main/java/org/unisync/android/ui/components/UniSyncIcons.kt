package org.unisync.android.ui.components

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Groups
import androidx.compose.material.icons.outlined.Groups
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.outlined.Bolt
import androidx.compose.material.icons.outlined.ContentPaste
import androidx.compose.material.icons.outlined.Devices
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.SwapHoriz
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.BatteryChargingFull
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.BrightnessAuto
import androidx.compose.material.icons.rounded.Call
import androidx.compose.material.icons.rounded.CameraAlt
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Cloud
import androidx.compose.material.icons.rounded.CloudDownload
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material.icons.rounded.Computer
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.ContentPaste
import androidx.compose.material.icons.rounded.DarkMode
import androidx.compose.material.icons.rounded.Download
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Devices
import androidx.compose.material.icons.rounded.DocumentScanner
import androidx.compose.material.icons.rounded.DragHandle
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.Email
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.FlashOff
import androidx.compose.material.icons.rounded.FlashOn
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.FormatPaint
import androidx.compose.material.icons.rounded.Gavel
import androidx.compose.material.icons.rounded.HealthAndSafety
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material.icons.rounded.Info
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.Keyboard
import androidx.compose.material.icons.rounded.Language
import androidx.compose.material.icons.rounded.LightMode
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.LocalFireDepartment
import androidx.compose.material.icons.rounded.LocalOffer
import androidx.compose.material.icons.rounded.LocalShipping
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.Layers
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Notifications
import androidx.compose.material.icons.rounded.OfflinePin
import androidx.compose.material.icons.rounded.Palette
import androidx.compose.material.icons.rounded.PhoneAndroid
import androidx.compose.material.icons.rounded.Pin
import androidx.compose.material.icons.rounded.PrivacyTip
import androidx.compose.material.icons.rounded.PushPin
import androidx.compose.material.icons.rounded.QrCode2
import androidx.compose.material.icons.rounded.QrCodeScanner
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material.icons.rounded.Shield
import androidx.compose.material.icons.rounded.Sms
import androidx.compose.material.icons.rounded.Storage
import androidx.compose.material.icons.rounded.SwapHoriz
import androidx.compose.material.icons.rounded.TextFields
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material.icons.rounded.VerifiedUser
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material.icons.rounded.ZoomIn
import androidx.compose.ui.graphics.vector.ImageVector

/**
 * Single place that maps UniSync concepts to Material Symbols *Rounded* (DESIGN.md §5 icon table),
 * served by `androidx.compose.material:material-icons-extended`.
 */
object UniSyncIcons {
    val Clipboard: ImageVector get() = Icons.Rounded.ContentPaste
    val ClipboardOutlined: ImageVector get() = Icons.Outlined.ContentPaste
    val Copy: ImageVector get() = Icons.Rounded.ContentCopy
    val Circle: ImageVector get() = Icons.Rounded.Devices
    val Teams: ImageVector get() = Icons.Rounded.Groups
    val TeamsOutlined: ImageVector get() = Icons.Outlined.Groups
    val CircleOutlined: ImageVector get() = Icons.Outlined.Devices
    val Capture: ImageVector get() = Icons.Rounded.Bolt
    val CaptureOutlined: ImageVector get() = Icons.Outlined.Bolt
    val Settings: ImageVector get() = Icons.Rounded.Settings
    val SettingsOutlined: ImageVector get() = Icons.Outlined.Settings
    val Transfers: ImageVector get() = Icons.Rounded.SwapHoriz
    val TransfersOutlined: ImageVector get() = Icons.Outlined.SwapHoriz
    val E2eeOnline: ImageVector get() = Icons.Rounded.VerifiedUser
    val LocalOnly: ImageVector get() = Icons.Rounded.Lock
    val ShieldIdle: ImageVector get() = Icons.Rounded.Shield
    val CloudLock: ImageVector get() = Icons.Rounded.Cloud
    val Syncing: ImageVector get() = Icons.Rounded.Refresh
    val TypeText: ImageVector get() = Icons.Rounded.TextFields
    val TypeCode: ImageVector get() = Icons.Rounded.Code
    val TypeUrl: ImageVector get() = Icons.Rounded.Language
    val TypeRich: ImageVector get() = Icons.Rounded.FormatPaint
    val TypeImage: ImageVector get() = Icons.Rounded.Image
    val TypeFile: ImageVector get() = Icons.Rounded.Description
    val TypeFolder: ImageVector get() = Icons.Rounded.Folder
    val TypeColor: ImageVector get() = Icons.Rounded.Palette
    val Lazy: ImageVector get() = Icons.Rounded.CloudDownload
    val Cached: ImageVector get() = Icons.Rounded.OfflinePin
    val Ocr: ImageVector get() = Icons.Rounded.DocumentScanner
    val Pin: ImageVector get() = Icons.Rounded.PushPin
    val Tag: ImageVector get() = Icons.Rounded.LocalOffer
    val Delete: ImageVector get() = Icons.Rounded.Delete
    val Share: ImageVector get() = Icons.Rounded.Share
    val Edit: ImageVector get() = Icons.Rounded.Edit
    val Check: ImageVector get() = Icons.Rounded.Check
    val CheckCircle: ImageVector get() = Icons.Rounded.CheckCircle
    val Close: ImageVector get() = Icons.Rounded.Close
    val ArrowBack: ImageVector get() = Icons.AutoMirrored.Rounded.ArrowBack
    val Search: ImageVector get() = Icons.Rounded.Search
    val Qr: ImageVector get() = Icons.Rounded.QrCode2
    val QrScanner: ImageVector get() = Icons.Rounded.QrCodeScanner
    val Camera: ImageVector get() = Icons.Rounded.CameraAlt
    val FlashOn: ImageVector get() = Icons.Rounded.FlashOn
    val FlashOff: ImageVector get() = Icons.Rounded.FlashOff
    val PinCode: ImageVector get() = Icons.Rounded.Pin
    val Keyboard: ImageVector get() = Icons.Rounded.Keyboard
    val Notifications: ImageVector get() = Icons.Rounded.Notifications
    val Phone: ImageVector get() = Icons.Rounded.PhoneAndroid
    val Computer: ImageVector get() = Icons.Rounded.Computer
    val More: ImageVector get() = Icons.Rounded.MoreVert
    val DragHandle: ImageVector get() = Icons.Rounded.DragHandle
    val ExpandUp: ImageVector get() = Icons.Rounded.ExpandLess
    val Expand: ImageVector get() = Icons.Rounded.ExpandMore
    val Open: ImageVector get() = Icons.AutoMirrored.Rounded.OpenInNew
    val Next: ImageVector get() = Icons.AutoMirrored.Rounded.KeyboardArrowRight
    val Zoom: ImageVector get() = Icons.Rounded.ZoomIn
    val Save: ImageVector get() = Icons.Rounded.Download
    val Stack: ImageVector get() = Icons.Rounded.Layers
    val Add: ImageVector get() = Icons.Rounded.Add
    val Link: ImageVector get() = Icons.Rounded.Link
    val Dark: ImageVector get() = Icons.Rounded.DarkMode
    val Light: ImageVector get() = Icons.Rounded.LightMode
    val SystemTheme: ImageVector get() = Icons.Rounded.BrightnessAuto
    val Storage: ImageVector get() = Icons.Rounded.Storage
    val Privacy: ImageVector get() = Icons.Rounded.PrivacyTip
    val Info: ImageVector get() = Icons.Rounded.Info
    val License: ImageVector get() = Icons.Rounded.Gavel
    val Warning: ImageVector get() = Icons.Rounded.Warning
    val OtpKey: ImageVector get() = Icons.Rounded.Key
    val OtpKeyOutlined: ImageVector get() = Icons.Outlined.Key
    val Visibility: ImageVector get() = Icons.Rounded.Visibility
    val VisibilityOff: ImageVector get() = Icons.Rounded.VisibilityOff
    val Burn: ImageVector get() = Icons.Rounded.LocalFireDepartment
    val Sms: ImageVector get() = Icons.Rounded.Sms
    val Email: ImageVector get() = Icons.Rounded.Email
    val Call: ImageVector get() = Icons.Rounded.Call
    val Tracking: ImageVector get() = Icons.Rounded.LocalShipping
    val Battery: ImageVector get() = Icons.Rounded.BatteryChargingFull
    val Health: ImageVector get() = Icons.Rounded.HealthAndSafety
    val Rules: ImageVector get() = Icons.Rounded.Tune
}
