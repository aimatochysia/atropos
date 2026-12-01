package io.github.aimatochysia.atropos

import android.app.Activity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbEndpoint
import android.hardware.usb.UsbInterface
import android.hardware.usb.UsbManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.core.content.ContextCompat
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel.Result
import java.util.concurrent.Executors

/**
 * FIDO2 security keys plugged into the phone (USB-C or an adapter). This
 * class only moves 64-byte HID reports: the Rust core does the CTAPHID
 * framing and every CTAP2 message.
 */
class UsbFido(private val activity: Activity) {
    private val main = Handler(Looper.getMainLooper())
    private val io = Executors.newSingleThreadExecutor()
    private val usb = activity.getSystemService(Context.USB_SERVICE) as UsbManager
    private var waiting: Result? = null
    private var receiver: BroadcastReceiver? = null
    private var conn: UsbDeviceConnection? = null
    private var iface: UsbInterface? = null
    private var epIn: UsbEndpoint? = null
    private var epOut: UsbEndpoint? = null

    fun handle(call: MethodCall, result: Result) {
        when (call.method) {
            "waitForKey" -> waitForKey(result)
            "io" -> {
                val data = call.argument<ByteArray>("data") ?: ByteArray(0)
                val c = conn
                val i = epIn
                val o = epOut
                if (c == null || i == null || o == null) {
                    result.success(ByteArray(0))
                    return
                }
                io.execute {
                    val r = if (data.isNotEmpty()) {
                        c.bulkTransfer(o, data, data.size, 1000)
                        ByteArray(0)
                    } else {
                        val buf = ByteArray(64)
                        val n = c.bulkTransfer(i, buf, buf.size, 200)
                        if (n == 64) buf else ByteArray(0)
                    }
                    main.post { result.success(r) }
                }
            }
            "close" -> {
                close()
                result.success(null)
            }
            "cancel" -> {
                cancel()
                result.success(null)
            }
            else -> result.notImplemented()
        }
    }

    /**
     * The FIDO interface of a key: HID with an interrupt IN and OUT endpoint
     * of 64 bytes (keyboards and OTP interfaces use 8-byte reports).
     */
    private fun fidoInterface(d: UsbDevice): Triple<UsbInterface, UsbEndpoint, UsbEndpoint>? {
        for (n in 0 until d.interfaceCount) {
            val f = d.getInterface(n)
            if (f.interfaceClass != UsbConstants.USB_CLASS_HID) continue
            var inEp: UsbEndpoint? = null
            var outEp: UsbEndpoint? = null
            for (e in 0 until f.endpointCount) {
                val ep = f.getEndpoint(e)
                if (ep.type != UsbConstants.USB_ENDPOINT_XFER_INT || ep.maxPacketSize != 64) continue
                if (ep.direction == UsbConstants.USB_DIR_IN) inEp = ep else outEp = ep
            }
            if (inEp != null && outEp != null) return Triple(f, inEp, outEp)
        }
        return null
    }

    private fun candidate(): UsbDevice? = usb.deviceList.values.firstOrNull { fidoInterface(it) != null }

    /** Answers true once a key is plugged in and opened, false if cancelled. */
    private fun waitForKey(result: Result) {
        waiting?.success(false)
        waiting = result
        close()
        val d = candidate()
        if (d != null) {
            ask(d)
            return
        }
        listen()
    }

    private fun listen() {
        stopListening()
        val r = object : BroadcastReceiver() {
            override fun onReceive(ctx: Context, intent: Intent) {
                when (intent.action) {
                    UsbManager.ACTION_USB_DEVICE_ATTACHED -> {
                        val d = candidate() ?: return
                        ask(d)
                    }
                    PERMISSION -> {
                        val d = device(intent) ?: candidate() ?: return
                        if (intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)) {
                            open(d)
                        } else {
                            fail("Atropos needs permission to use the security key.")
                        }
                    }
                }
            }
        }
        val filter = IntentFilter().apply {
            addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED)
            addAction(PERMISSION)
        }
        ContextCompat.registerReceiver(activity, r, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
        receiver = r
    }

    @Suppress("DEPRECATION")
    private fun device(intent: Intent): UsbDevice? =
        if (Build.VERSION.SDK_INT >= 33) {
            intent.getParcelableExtra(UsbManager.EXTRA_DEVICE, UsbDevice::class.java)
        } else {
            intent.getParcelableExtra(UsbManager.EXTRA_DEVICE)
        }

    private fun ask(d: UsbDevice) {
        if (usb.hasPermission(d)) {
            open(d)
            return
        }
        if (receiver == null) listen()
        val intent = Intent(PERMISSION).setPackage(activity.packageName)
        val flags = if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
        usb.requestPermission(d, PendingIntent.getBroadcast(activity, 0, intent, flags))
    }

    private fun open(d: UsbDevice) {
        val (f, i, o) = fidoInterface(d) ?: return fail("That is not a FIDO2 security key.")
        val c = usb.openDevice(d) ?: return fail("Could not open the security key. Plug it in again.")
        if (!c.claimInterface(f, true)) {
            c.close()
            return fail("Another app is using the security key.")
        }
        conn = c
        iface = f
        epIn = i
        epOut = o
        stopListening()
        val r = waiting
        waiting = null
        r?.success(true)
    }

    private fun fail(message: String) {
        stopListening()
        val r = waiting
        waiting = null
        r?.error("usb", message, null)
    }

    private fun stopListening() {
        receiver?.let {
            try {
                activity.unregisterReceiver(it)
            } catch (_: Exception) {
            }
        }
        receiver = null
    }

    fun close() {
        val c = conn
        val f = iface
        if (c != null) {
            if (f != null) c.releaseInterface(f)
            c.close()
        }
        conn = null
        iface = null
        epIn = null
        epOut = null
    }

    /** Stops waiting (the person cancelled, or NFC found a key first). */
    fun cancel() {
        stopListening()
        waiting?.success(false)
        waiting = null
        close()
    }

    companion object {
        private const val PERMISSION = "io.github.aimatochysia.atropos.USB_FIDO_PERMISSION"
    }
}
