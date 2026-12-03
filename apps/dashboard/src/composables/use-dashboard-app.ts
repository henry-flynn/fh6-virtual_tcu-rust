import type { DriveMode } from '@virtual-tcu/shared/types/ws'
import type { CSSProperties } from 'vue'
import type { ConfigMap } from '@/types/ws'
import { useTcuStore } from '@virtual-tcu/shared/composables/useTcuStore'
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'

const DESIGN_MIN_W = 1480
const DESIGN_MIN_H = 860

export function useDashboardApp() {
  const { t } = useI18n()
  const store = useTcuStore()

  const isFullUi = computed(() => store.uiMode.value === 'full')

  const mainGridClass = computed(() =>
    isFullUi.value
      ? 'bg-tcu-border grid min-h-0 grid-cols-[260px_1fr_380px] gap-px'
      : 'bg-tcu-border grid min-h-0 grid-cols-[260px_1fr_300px] gap-px',
  )

  const vw = ref(typeof window !== 'undefined' ? window.innerWidth : DESIGN_MIN_W)
  const vh = ref(typeof window !== 'undefined' ? window.innerHeight : DESIGN_MIN_H)

  function onResize() {
    vw.value = window.innerWidth
    vh.value = window.innerHeight
  }

  onMounted(() => {
    window.addEventListener('resize', onResize, { passive: true })
    onResize()
  })

  onUnmounted(() => {
    window.removeEventListener('resize', onResize)
  })

  const viewportStyle = computed<CSSProperties>(() => {
    const w = Math.max(320, vw.value)
    const h = Math.max(240, vh.value)
    const scale = Math.min(1, w / DESIGN_MIN_W, h / DESIGN_MIN_H)
    if (scale >= 0.999) {
      return {
        width: '100vw',
        height: '100vh',
        transform: 'none',
      }
    }
    return {
      width: `${w / scale}px`,
      height: `${h / scale}px`,
      transform: `scale(${scale})`,
      transformOrigin: 'top left',
    }
  })

  function onSetConfig(key: string, value: string | number | boolean) {
    store.setConfig(key, value)
  }

  function onSaveNetworkAndRestart(
    host: string,
    webPort: number,
    udpPort: number,
    udpHubEnabled: boolean,
    udpHubTargets: string,
  ) {
    store.saveNetworkAndRestart(host, webPort, udpPort, udpHubEnabled, udpHubTargets)
  }

  function onExportProfile() {
    store.exportProfile()
  }

  function onOpenImport() {
    store.openImportProfile(t('modal.importTitle'))
  }

  return {
    store,
    isFullUi,
    mainGridClass,
    viewportStyle,
    mode: store.mode,
    connected: store.connected,
    live: store.live,
    shiftCount: store.shiftCount,
    packetsTotal: store.packetsTotal,
    telemetry: store.telemetry,
    logStatus: store.logStatus,
    shiftHistory: store.shiftHistory,
    sessionStats: store.sessionStats,
    watchdogStuck: store.watchdogStuck,
    systemLogs: store.systemLogs,
    telemetryLogs: store.telemetryLogs,
    config: store.config as ConfigMap,
    modal: store.modal,
    onSetMode: (mode: string) => store.setMode(mode as DriveMode),
    onLogStart: (mode: string) =>
      store.logStart(mode as 'events' | 'all', String(store.config.log_output_format ?? 'bin.gz')),
    onSetConfig,
    onSaveNetworkAndRestart,
    onResetConfig: store.resetConfig,
    onRestartBackend: store.restartBackend,
    onLogStop: (saveAs?: 'file' | 'fusion_snapshot') => store.logStop(saveAs),
    onTriggerFusionSnapshot: () => store.triggerFusionSnapshot('manual_dump'),
    onExportProfile,
    onOpenImport,
    onCloseModal: store.closeModal,
    onConfirmModal: store.confirmModal,
    onModalText: (text: string) => {
      store.modal.text = text
    },
  }
}
