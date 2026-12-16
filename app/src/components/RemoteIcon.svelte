<!-- RemoteIcon: a TV remote, drawn as the Lucide icons are (which have none). -->
<script>
  let { size = 16, ...rest } = $props();
</script>

<svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" {...rest}>
  <rect x="6.5" y="1.5" width="11" height="21" rx="3" />
  <circle cx="12" cy="8" r="2.5" />
  <path d="M10 14.5h.01M14 14.5h.01M10 18.5h.01M14 18.5h.01" />
</svg>
