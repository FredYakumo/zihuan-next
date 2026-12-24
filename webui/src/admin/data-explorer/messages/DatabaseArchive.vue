<template>
  <t-button variant="text" theme="primary" :disabled="!row.enabled || busy" @click="transfer()">导出</t-button>
  <t-button variant="text" :disabled="!row.enabled || busy" @click="choosing = true">导入</t-button>
  <input ref="picker" type="file" hidden multiple @change="selectFiles" />
  <input ref="folder" type="file" hidden webkitdirectory multiple @change="selectFiles" />
  <t-dialog v-model:visible="choosing" attach="body" placement="center" header="导入项目备份" :footer="false">
    <p>选择一个 ZIP、同一备份的全部分卷，或包含一组分卷的文件夹。</p>
    <t-space>
      <t-button @click="picker?.click()">选择文件</t-button>
      <t-button variant="outline" @click="folder?.click()">选择文件夹</t-button>
    </t-space>
  </t-dialog>
  <t-dialog
    v-model:visible="confirming"
    attach="body"
    placement="center"
    header="确认覆盖项目数据"
    theme="warning"
    confirm-btn="覆盖并导入"
    @confirm="transfer(selected, selectedCount)"
  >
    将用「{{ selected?.name }}」替换「{{ row.name }}」（{{ row.id }}）中的全部项目表数据，
    包括消息、权限和定时任务。请先备份，并仅导入可信的 ZIP 文件。
  </t-dialog>
  <t-dialog
    :visible="busy"
    attach="body"
    placement="center"
    :header="`${action} · ${row.name}`"
    :footer="false"
    :close-btn="false"
    :close-on-overlay-click="false"
    :close-on-esc-keydown="false"
  >
    <t-space direction="vertical" style="width: 100%">
      <t-space align="center">
        <t-loading size="small" />
        {{ status }}
      </t-space>
      <t-progress :percentage="percent" />
      <div v-if="volumeLabel">{{ volumeLabel }}</div>
      <t-button v-if="saveFolder" @click="saveFolder()">选择保存文件夹</t-button>
      <t-button v-if="saveFolder" variant="outline" @click="useDownloads?.()">使用浏览器多文件下载</t-button>
    </t-space>
  </t-dialog>
</template>

<script setup lang="ts">
import { ref } from "vue";
import { MessagePlugin } from "tdesign-vue-next";
import { request } from "../../../api/client";
import type { ExplorerLibrary } from "../shared/useExplorer";

const props = defineProps<{ row: ExplorerLibrary }>();
const emit = defineEmits<{ imported: [] }>();
const picker = ref<HTMLInputElement>();
const folder = ref<HTMLInputElement>();
const choosing = ref(false);
const saveFolder = ref<() => void>();
const useDownloads = ref<() => void>();
const selected = ref<File>();
const selectedCount = ref(0);
const volumeLabel = ref("");
const confirming = ref(false);
const busy = ref(false);
const action = ref("");
const status = ref("");
const percent = ref(0);

const volumeSize = 512 * 1024 * 1024;

function selectFiles(event: Event) {
    const input = event.target as HTMLInputElement;
    let files = Array.from(input.files ?? []);
    input.value = "";
    if (input === folder.value) files = files.filter(file => /\.zip(?:\.\d+)?$/i.test(file.name));
    if (files.length === 1 && /\.zip$/i.test(files[0].name)) {
        selected.value = files[0];
    } else {
        const parts = files.map(file => {
            const match = /^(.*-bytes(\d+)\.zip)\.(\d{3,})$/.exec(file.name);
            return { file, name: match?.[1], size: Number(match?.[2]), index: Number(match?.[3]) };
        }).sort((left, right) => left.index - right.index);
        const first = parts[0];
        if (!first?.name || !Number.isSafeInteger(first.size) || parts.some(part => part.name !== first.name)) {
            void MessagePlugin.error("请选择单个 ZIP 或同一备份的全部分卷");
            return;
        }
        const count = Math.ceil(first.size / volumeSize);
        if (count < 2 || parts.length !== count || parts.some((part, index) =>
            part.index !== index + 1 || part.file.size !== Math.min(volumeSize, first.size - index * volumeSize))) {
            void MessagePlugin.error(`应有 ${count} 卷，请检查是否缺卷、重复或下载不完整`);
            return;
        }
        selected.value = new File(parts.map(part => part.file), first.name, { type: "application/zip" });
    }
    selectedCount.value = files.length;
    choosing.value = false;
    confirming.value = true;
}

async function download(response: Response) {
    const size = Number(response.headers.get("X-Archive-Size"));
    if (!response.body || !Number.isSafeInteger(size) || size <= 0) throw new Error("无法读取备份大小");
    const count = Math.ceil(size / volumeSize);
    const base = `zihuan-${props.row.name.replace(/[\\/:*?"<>|]/g, "_").slice(0, 48)}-${Date.now()}`;
    const browser = window as Window & {
        showDirectoryPicker?: (options: { mode: "readwrite" }) => Promise<FileSystemDirectoryHandle>;
    };
    let directory: FileSystemDirectoryHandle | undefined;
    if (count > 1 && browser.showDirectoryPicker) {
        status.value = `共 ${count} 卷，请选择保存位置`;
        try {
            directory = await new Promise<FileSystemDirectoryHandle | undefined>((resolve, reject) => {
                saveFolder.value = () => browser.showDirectoryPicker!({ mode: "readwrite" }).then(resolve, reject);
                useDownloads.value = () => resolve(undefined);
            });
        } finally {
            saveFolder.value = undefined;
            useDownloads.value = undefined;
        }
    }
    if (count > 1 && !directory) void MessagePlugin.info(`请允许浏览器下载多个文件，共 ${count} 卷`);
    const reader = response.body.getReader();
    let received = 0;
    let index = 1;
    let chunks: Blob[] = [];
    try {
        while (true) {
            const { done, value } = await reader.read();
            if (done) break;
            if (received + value.length > size) throw new Error("备份大小异常");
            let offset = 0;
            while (offset < value.length) {
                const length = Math.min(value.length - offset, volumeSize - received % volumeSize);
                chunks.push(new Blob([value.slice(offset, offset + length)]));
                offset += length;
                received += length;
                percent.value = 80 + Math.floor(received / size * 19);
                status.value = count === 1 ? "正在下载 ZIP…" : `正在保存第 ${index} / ${count} 卷`;
                if (received % volumeSize && received !== size) continue;
                const name = count === 1 ? `${base}.zip` : `${base}-bytes${size}.zip.${String(index).padStart(3, "0")}`;
                const blob = new Blob(chunks, { type: count === 1 ? "application/zip" : "application/octet-stream" });
                chunks = [];
                if (directory) {
                    const handle = await directory.getFileHandle(name, { create: true });
                    const writer = await handle.createWritable();
                    await blob.stream().pipeTo(writer);
                } else {
                    const link = document.createElement("a");
                    link.href = URL.createObjectURL(blob);
                    link.download = name;
                    link.click();
                    window.setTimeout(() => URL.revokeObjectURL(link.href), 30000);
                }
                index++;
            }
        }
        if (received !== size) throw new Error("备份下载不完整，请重新导出");
    } finally {
        await reader.cancel();
    }
}

async function transfer(file?: File, count = 0) {
    if (busy.value) return;
    confirming.value = false;
    busy.value = true;
    action.value = file ? "导入" : "导出";
    status.value = file ? "正在上传并校验备份…" : "正在读取项目表…";
    percent.value = 0;
    const split = file && count > 1;
    volumeLabel.value = split ? `正在上传第 1 / ${count} 卷` : "";
    const path = `/explorer/libraries/${encodeURIComponent(props.row.id)}/archive`;
    const controller = new AbortController();
    async function poll() {
        try {
            const data = await request<{ uploaded: number } | { table: string; percent: number; done: number; total: number; offset?: number } | null>(
                "GET", `${path}/progress`,
            );
            if (controller.signal.aborted) return;
            if (data && "uploaded" in data && file) {
                if (split) {
                    volumeLabel.value = `正在上传第 ${Math.ceil(data.uploaded / volumeSize)} / ${count} 卷`;
                } else {
                    status.value = "正在上传备份…";
                }
                percent.value = Math.min(20, Math.floor(data.uploaded / file.size * 20));
            } else if (data) {
                if (split) {
                    const current = Math.min(count, Math.max(1, Math.ceil((data.offset ?? 0) / volumeSize)));
                    volumeLabel.value = `正在导入第 ${current} / ${count} 卷`;
                }
                percent.value = split ? 20 + Math.floor(data.percent * 0.8) : file ? data.percent : Math.floor(data.percent * 0.8);
                status.value = `${data.table} · ${data.done.toLocaleString()} / ${data.total.toLocaleString()} 行`;
            }
        } catch {
            if (!controller.signal.aborted) status.value = "正在重新获取进度…";
        }
        if (!controller.signal.aborted) window.setTimeout(poll, 150);
    }
    try {
        void poll();
        const response = await fetch(`/api${path}${split ? "?split=true" : ""}`, file
            ? { method: "POST", headers: { "Content-Type": "application/zip" }, body: file }
            : { cache: "no-store" });
        controller.abort();
        if (!response.ok) {
            const error = await response.json().catch(() => null);
            throw new Error(error?.error || response.statusText);
        }
        if (file) {
            await response.json();
            emit("imported");
        } else {
            percent.value = 80;
            await download(response);
        }
        percent.value = 100;
        void MessagePlugin.success(`${action.value}完成`);
    } catch (error) {
        void MessagePlugin.error(`${action.value}失败 · ${error instanceof Error ? error.message : String(error)}`);
    } finally {
        controller.abort();
        busy.value = false;
        selected.value = undefined;
    }
}
</script>
