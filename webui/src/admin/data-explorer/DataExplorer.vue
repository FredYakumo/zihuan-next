<template>
  <section class="page data-explorer-page">
    <AdminPageHeader title="数据检索" />
    <nav class="explorer-entry-grid" aria-label="数据检索入口">
      <RouterLink class="explorer-entry" to="/data-explorer/models">
        <span class="entry-icon" aria-hidden="true"><ChartBarIcon /></span>
        <span class="entry-title">模型统计</span>
        <ChevronRightIcon class="entry-arrow" aria-hidden="true" />
      </RouterLink>
      <RouterLink class="explorer-entry" v-for="entry in entries" :key="entry.path" :to="`/data-explorer/${entry.path}`">
        <span class="entry-icon" aria-hidden="true"><component :is="entry.icon" /></span>
        <span class="entry-title">{{ entry.title }}</span>
        <ChevronRightIcon class="entry-arrow" aria-hidden="true" />
      </RouterLink>
    </nav>
  </section>
</template>

<script setup lang="ts">
import AdminPageHeader from "../components/AdminPageHeader.vue";
import { ChartBarIcon, ChevronRightIcon, ChatIcon, ServerIcon, ImageIcon, HistoryIcon } from "tdesign-icons-vue-next";
import { RouterLink } from "vue-router";
const entries = [
  { path: "messages", title: "聊天记录", icon: ChatIcon },
  { path: "memories", title: "记忆", icon: ServerIcon },
  { path: "images", title: "图片库", icon: ImageIcon },
  { path: "contexts", title: "上下文", icon: HistoryIcon },
];
</script>

<style scoped lang="scss">
@use "./DataExplorer" as *;
</style>
