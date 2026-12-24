<template>
  <LibraryPanel
    v-model:query="query"
    capability="memories"
    :rows="rows"
    :plugins="plugins"
    :loading="loading"
    @open="open"
    @refresh="refresh"
    @refresh-row="onRefreshRow"
  />
</template>

<script setup lang="ts">
import LibraryPanel from "../shared/LibraryPanel.vue";
import { useMemoriesByPlugin, type ByPluginEmit, type ByPluginProps } from "./ByPlugin";

const props = defineProps<ByPluginProps>();
const emit = defineEmits<ByPluginEmit>();
const { query, refresh, onRefreshRow, open } = useMemoriesByPlugin(props, emit);
</script>
