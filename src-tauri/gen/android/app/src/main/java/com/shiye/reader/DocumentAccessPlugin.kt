package com.shiye.reader

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread

/**
 * Native file boundary for 拾页.
 *
 * ACTION_OPEN_DOCUMENT grants access only to one user-picked document. The
 * document stream is copied in 64 KiB chunks into a directory that Rust
 * preallocated inside app-private storage; the frontend never supplies paths
 * and never receives a content URI. Cancellation is checked between chunks.
 */
@InvokeArg
class PickArgs {
  lateinit var jobId: String
  lateinit var targetDir: String
  var maxBytes: Long = 209715200L
  var mode: String = "book"
}

@InvokeArg
class CancelArgs {
  lateinit var jobId: String
}

private class CopyCancelledException : Exception()
private class CopyTooLargeException : Exception()

@TauriPlugin
class DocumentAccessPlugin(private val activity: Activity) : Plugin(activity) {
  private val cancelledJobs = ConcurrentHashMap<String, AtomicBoolean>()
  private var pendingPick: PickArgs? = null

  @Command
  fun pickAndCopy(invoke: Invoke) {
    if (pendingPick != null) {
      invoke.reject("另一个文件选择正在进行")
      return
    }
    try {
      val args = invoke.parseArgs(PickArgs::class.java)
      if (args.maxBytes <= 0L || args.maxBytes > 209715200L) {
        invoke.reject("文件大小上限无效")
        return
      }
      if (args.mode != "book" && args.mode != "image") {
        invoke.reject("不支持的选择模式")
        return
      }
      cancelledJobs[args.jobId] = AtomicBoolean(false)
      pendingPick = args
      val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
        addCategory(Intent.CATEGORY_OPENABLE)
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        if (args.mode == "image") {
          type = "image/*"
        } else {
          // Many providers label Markdown or EPUB as octet-stream, so the
          // system picker deliberately shows all files; Rust validates the
          // format and content before anything reaches the shelf.
          type = "*/*"
        }
      }
      startActivityForResult(invoke, intent, "onPickResult")
    } catch (error: Exception) {
      pendingPick = null
      try {
        invoke.reject(error.message ?: "无法打开系统文件选择器")
      } catch (_: Exception) {
      }
    }
  }

  @ActivityCallback
  fun onPickResult(invoke: Invoke, result: ActivityResult) {
    val args = pendingPick
    pendingPick = null
    if (args == null) {
      invoke.resolve(cancelledResult())
      return
    }
    val uri: Uri? = result.data?.data
    if (result.resultCode != Activity.RESULT_OK || uri == null) {
      finishResolve(invoke, args.jobId, cancelledResult())
      return
    }
    val cancelFlag = cancelledJobs[args.jobId] ?: AtomicBoolean(false)
    thread(name = "shiye-document-copy", isDaemon = true) {
      copyToPrivateStaging(activity, invoke, args, uri, cancelFlag)
    }
  }

  @Command
  fun cancelCopy(invoke: Invoke) {
    try {
      val args = invoke.parseArgs(CancelArgs::class.java)
      cancelledJobs[args.jobId]?.set(true)
      val result = JSObject()
      result.put("cancelled", true)
      invoke.resolve(result)
    } catch (error: Exception) {
      invoke.reject(error.message ?: "取消失败")
    }
  }

  private fun copyToPrivateStaging(
    activity: Activity,
    invoke: Invoke,
    args: PickArgs,
    uri: Uri,
    cancelFlag: AtomicBoolean,
  ) {
    var part: File? = null
    try {
      if (cancelFlag.get()) throw CopyCancelledException()

      val resolver = activity.contentResolver
      var displayName = "未命名文件"
      var providerSize: Long? = null
      try {
        resolver.query(
          uri,
          arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
          null,
          null,
          null,
        )?.use { cursor ->
          if (cursor.moveToFirst()) {
            val nameIndex = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            val sizeIndex = cursor.getColumnIndex(OpenableColumns.SIZE)
            if (nameIndex >= 0 && !cursor.isNull(nameIndex)) {
              displayName = cursor.getString(nameIndex) ?: displayName
            }
            if (sizeIndex >= 0 && !cursor.isNull(sizeIndex)) {
              providerSize = cursor.getLong(sizeIndex)
            }
          }
        }
      } catch (_: Exception) {
        // Some cloud providers do not expose a query cursor. The stream copy
        // below still enforces the real byte limit and reports the actual size.
      }
      if (displayName.isBlank()) displayName = "未命名文件"

      // Defense in depth: Rust preallocates a path inside app-private storage.
      // Refuse any other directory before touching the filesystem.
      val privateRoot = File(activity.applicationInfo.dataDir).canonicalFile
      val targetDir = File(args.targetDir).canonicalFile
      val allowedPrefix = privateRoot.path + File.separator
      if (!targetDir.path.startsWith(allowedPrefix)) {
        throw SecurityException("目标目录不在应用私有存储内")
      }
      if (!targetDir.exists() && !targetDir.mkdirs()) {
        throw IOException("无法创建暂存目录")
      }
      part = File(targetDir, "source.part")
      val destination = File(targetDir, "source")
      part.delete()
      destination.delete()

      var total = 0L
      val input = resolver.openInputStream(uri) ?: throw IOException("无法读取所选文件")
      input.use { stream ->
        FileOutputStream(part).use { output ->
          val buffer = ByteArray(64 * 1024)
          while (true) {
            if (cancelFlag.get()) throw CopyCancelledException()
            val read = stream.read(buffer)
            if (read < 0) break
            if (read == 0) continue
            total += read
            if (total > args.maxBytes) throw CopyTooLargeException()
            output.write(buffer, 0, read)
          }
          output.flush()
          output.fd.sync()
        }
      }
      if (cancelFlag.get()) throw CopyCancelledException()
      if (total <= 0L) {
        part.delete()
        finishReject(invoke, args.jobId, "所选文件是空的")
        return
      }
      if (!part.renameTo(destination)) {
        throw IOException("无法完成文件暂存")
      }
      part = null
      val result = JSObject()
      result.put("cancelled", false)
      result.put("displayName", displayName)
      result.put("mime", resolver.getType(uri) ?: "")
      result.put("size", total)
      if (providerSize != null && providerSize >= 0) {
        // `size` remains the actual copied byte count, never the provider's
        // declaration. The declared value is intentionally not trusted.
      }
      finishResolve(invoke, args.jobId, result)
    } catch (_: CopyCancelledException) {
      part?.delete()
      finishResolve(invoke, args.jobId, cancelledResult())
    } catch (_: CopyTooLargeException) {
      part?.delete()
      finishReject(invoke, args.jobId, "文件超过可处理的大小上限")
    } catch (error: Throwable) {
      part?.delete()
      finishReject(invoke, args.jobId, error.message ?: "读取文件失败，请重试或重新选择")
    }
  }

  private fun cancelledResult(): JSObject {
    val result = JSObject()
    result.put("cancelled", true)
    return result
  }

  private fun finishResolve(invoke: Invoke, jobId: String, result: JSObject) {
    cancelledJobs.remove(jobId)
    activity.runOnUiThread {
      try {
        invoke.resolve(result)
      } catch (_: Exception) {
      }
    }
  }

  private fun finishReject(invoke: Invoke, jobId: String, message: String) {
    cancelledJobs.remove(jobId)
    activity.runOnUiThread {
      try {
        invoke.reject(message)
      } catch (_: Exception) {
      }
    }
  }
}

