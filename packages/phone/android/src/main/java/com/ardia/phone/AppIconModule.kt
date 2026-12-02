package com.ardia.phone

import android.app.Activity
import android.app.ActivityManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.pm.PackageManager
import android.os.Build
import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import kotlin.concurrent.thread

class AppIconModule : Module() {
    private val context: Context get() = appContext.reactContext ?: throw CodedException("ERR_NO_CONTEXT", "The app context is gone", null)

    override fun definition() = ModuleDefinition {
        Name("ArdiaPhoneAppIcon")

        AsyncFunction("choices") { -> AppIconChoices.choices(AppIcons.aliases(context)) }

        AsyncFunction("current") { -> AppIcons.wanted(context) }

        AsyncFunction("inUse") { -> AppIconChoices.currentId(AppIcons.enabledAliases(context)) }

        AsyncFunction("choose") { id: String ->
            AppIcons.want(context, id)?.let { refusal -> throw CodedException(refusal, "The app icon wasn't changed", null) }
            id
        }
    }
}

object AppIcons {
    private const val PREFERENCES = "ardia-app-icon"
    private const val PENDING = "pending"
    private const val CHANGES_FAILED = "app_icon_changes_failed"
    private const val UNKNOWN_ICON = "ERR_UNKNOWN_ICON"
    private const val NOT_SAVED = "ERR_ICON_NOT_SAVED"

    private val switching = Any()

    @Volatile
    private var mayNeedSwitching = true

    @Volatile
    private var countedRefusal = false

    private fun preferences(context: Context) = (context.applicationContext ?: context).getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)

    fun wanted(context: Context): String = synchronized(switching) {
        AppIconChoices.wanted(preferences(context).getString(PENDING, null), aliases(context))
    }

    fun want(context: Context, id: String): String? = synchronized(switching) {
        val found = aliases(context)
        if (AppIconChoices.offered(id, found) == null) return@synchronized UNKNOWN_ICON
        val pending = AppIconChoices.pendingAfterChoosing(id, found)
        val edit = preferences(context).edit()
        if (pending == null) edit.remove(PENDING) else edit.putString(PENDING, pending)
        if (!edit.commit()) return@synchronized NOT_SAVED
        mayNeedSwitching = true
        countedRefusal = false
        null
    }

    fun applyWanted(activity: Activity, stillAway: () -> Boolean) {
        if (!mayNeedSwitching) return
        val app = activity.applicationContext
        thread(name = "ArdiaAppIcon", isDaemon = true) {
            synchronized(switching) {
                if (!stillAway()) return@thread
                val pending = preferences(app).getString(PENDING, null)
                val switched = try {
                    val found = aliases(app)
                    val switch = pending?.let { AppIconChoices.switchTo(it, found) } ?: AppIconChoices.repair(found)
                    if (switch == null || switch.changesNothing) null else {
                        if (!stillAway()) return@thread
                        apply(app, switch)
                        AppIconChoices.current(aliases(app))
                    }
                } catch (refused: RuntimeException) {
                    if (!countedRefusal) PendingCounts.add(app, CHANGES_FAILED, UsageConsent.window(app))
                    countedRefusal = true
                    return@thread
                }
                if (pending != null) preferences(app).edit().remove(PENDING).commit()
                mayNeedSwitching = false
                if (switched != null) activity.runOnUiThread { showInRecents(activity, switched) }
            }
        }
    }

    fun aliases(context: Context): List<AppIconAlias> {
        val enabled = launcherActivities(context, 0).map { it.name }.toSet()
        return launcherActivities(context, PackageManager.MATCH_DISABLED_COMPONENTS).mapNotNull { info -> alias(info, info.name in enabled) }
    }

    fun enabledAliases(context: Context): List<AppIconAlias> = launcherActivities(context, 0).mapNotNull { info -> alias(info, true) }

    fun apply(context: Context, switch: AppIconSwitch) {
        val packageManager = context.packageManager
        val states = listOfNotNull(switch.enable?.let { it to PackageManager.COMPONENT_ENABLED_STATE_ENABLED }) +
            switch.disable.map { it to PackageManager.COMPONENT_ENABLED_STATE_DISABLED }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            packageManager.setComponentEnabledSettings(states.map { (name, state) -> PackageManager.ComponentEnabledSetting(ComponentName(context.packageName, name), state, PackageManager.DONT_KILL_APP) })
            return
        }
        for ((name, state) in states) packageManager.setComponentEnabledSetting(ComponentName(context.packageName, name), state, PackageManager.DONT_KILL_APP)
    }

    fun markTask(activity: Activity) {
        val context = activity.applicationContext
        thread(name = "ArdiaAppIcon", isDaemon = true) {
            runCatching {
                synchronized(switching) {
                    val found = aliases(context)
                    val missingEntry = AppIconChoices.repair(found)?.takeIf { it.disable.isEmpty() }
                    if (missingEntry != null) {
                        apply(context, missingEntry)
                        return@thread
                    }
                    val alias = AppIconChoices.current(found)
                    if (alias != null && alias.id != AppIconChoices.DEFAULT) activity.runOnUiThread { showInRecents(activity, alias) }
                }
            }
        }
    }

    fun showInRecents(activity: Activity, alias: AppIconAlias) {
        if (alias.iconResource == 0 || activity.isFinishing || activity.isDestroyed) return
        val description = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            ActivityManager.TaskDescription.Builder().setIcon(alias.iconResource).build()
        } else {
            @Suppress("DEPRECATION")
            ActivityManager.TaskDescription(null, alias.iconResource)
        }
        runCatching { activity.setTaskDescription(description) }
    }

    private fun alias(info: ActivityInfo, enabled: Boolean): AppIconAlias? {
        val id = info.metaData?.getString(AppIconChoices.META_DATA) ?: return null
        return AppIconAlias(id, info.name, enabled, info.iconResource)
    }

    private fun launcherActivities(context: Context, flags: Int): List<ActivityInfo> {
        val launcher = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER).setPackage(context.packageName)
        val all = flags or PackageManager.GET_META_DATA
        val found = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            context.packageManager.queryIntentActivities(launcher, PackageManager.ResolveInfoFlags.of(all.toLong()))
        } else {
            @Suppress("DEPRECATION")
            context.packageManager.queryIntentActivities(launcher, all)
        }
        return found.mapNotNull { it.activityInfo }.filter { it.packageName == context.packageName }
    }
}
