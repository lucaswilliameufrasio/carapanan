<script lang="ts" module>
  import Activity from '@lucide/svelte/icons/activity';
  import ArrowRight from '@lucide/svelte/icons/arrow-right';
  import Bell from '@lucide/svelte/icons/bell';
  import Chart from '@lucide/svelte/icons/chart-column';
  import Check from '@lucide/svelte/icons/check';
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import Circle from '@lucide/svelte/icons/circle';
  import Clock from '@lucide/svelte/icons/clock-3';
  import Ellipsis from '@lucide/svelte/icons/ellipsis';
  import File from '@lucide/svelte/icons/file-text';
  import Folder from '@lucide/svelte/icons/folder-git-2';
  import PullRequest from '@lucide/svelte/icons/git-pull-request';
  import Grid from '@lucide/svelte/icons/grid-2x2';
  import History from '@lucide/svelte/icons/history';
  import Inbox from '@lucide/svelte/icons/inbox';
  import Agents from '@lucide/svelte/icons/layout-grid';
  import List from '@lucide/svelte/icons/list';
  import Cards from '@lucide/svelte/icons/list-checks';
  import Filter from '@lucide/svelte/icons/list-filter';
  import Chat from '@lucide/svelte/icons/message-circle';
  import Monitor from '@lucide/svelte/icons/monitor';
  import Moon from '@lucide/svelte/icons/moon';
  import Pause from '@lucide/svelte/icons/pause';
  import Edit from '@lucide/svelte/icons/pencil';
  import Play from '@lucide/svelte/icons/play';
  import Plus from '@lucide/svelte/icons/plus';
  import Search from '@lucide/svelte/icons/search';
  import Settings from '@lucide/svelte/icons/settings-2';
  import Stop from '@lucide/svelte/icons/square';
  import Sun from '@lucide/svelte/icons/sun';
  import Terminal from '@lucide/svelte/icons/terminal';
  import X from '@lucide/svelte/icons/x';

  const icons = {
    Activity,
    Agents,
    ArrowRight,
    Bell,
    Cards,
    Chart,
    Chat,
    Check,
    ChevronDown,
    Circle,
    Clock,
    Edit,
    Ellipsis,
    File,
    Filter,
    Folder,
    Grid,
    History,
    Inbox,
    List,
    Monitor,
    Moon,
    Pause,
    Play,
    Plus,
    PullRequest,
    Search,
    Settings,
    Stop,
    Sun,
    Terminal,
    X,
  };
  export type IconName = keyof typeof icons;
</script>

<script lang="ts">
  let { name }: { name: IconName } = $props();
  const Shape = $derived(icons[name]);
</script>

<Shape aria-hidden="true" />
