import { api, errMsg } from "./api";
import { store } from "./store.svelte";
import { hasArt } from "./format";
import type {
  ArtKind, BrowseQuery, DiscoverCategory, DiscoverDetail, DiscoverFeedbackKind, DiscoverHome, DiscoverItem, GameInfo,
} from "./types";

export const SORTS: { id: string; label: string }[] = [
  { id: "trending", label: "Trending" },
  { id: "new", label: "New releases" },
  { id: "upcoming", label: "Upcoming" },
  { id: "rating", label: "Top rated" },
  { id: "title", label: "A–Z" },
];
export const sortLabel = (id: string | null | undefined) => SORTS.find((s) => s.id === (id ?? "trending"))?.label ?? "Trending";

export type Route =
  | { page: "home" }
  | { page: "browse"; query: BrowseQuery }
  | { page: "item"; key: string; hint?: DiscoverItem };

/** The library game a store item is (owned, or only its saves kept). */
export function libraryGameOf(item: DiscoverItem | null | undefined): GameInfo | null {
  const id = item?.library_game_id;
  return id ? (store.games.find((g) => g.info.id === id)?.info ?? null) : null;
}

/** A store item as Discover shows it: a game in the library keeps its library art (the art
 *  picked for it, if any) and rating, so it looks the same everywhere. */
export function show(item: DiscoverItem): DiscoverItem;
export function show(item: DiscoverItem | null): DiscoverItem | null;
export function show(item: DiscoverItem | null): DiscoverItem | null {
  const lib = libraryGameOf(item);
  if (!item || !lib) return item;
  const art = (kind: ArtKind, store_url: string | null | undefined) => {
    if (!hasArt(lib, kind)) return store_url ?? null;
    const url = store.artUrl(lib.id, kind);
    // Fetched outside rendering (it updates state); shown once it arrives.
    if (url == null) queueMicrotask(() => void store.ensureArt(lib.id, kind));
    return url;
  };
  return {
    ...item,
    cover_url: art("cover", item.cover_url),
    hero_url: art("hero", item.hero_url),
    header_url: art("header", item.header_url),
    rating: lib.metadata?.rating ?? item.rating,
  };
}

/** The library's summary of a store item's game, when it is in the library. */
export function librarySummary(item: DiscoverItem | null | undefined): string | null {
  const lib = libraryGameOf(item);
  return lib?.meta.description ?? lib?.metadata?.summary ?? null;
}

/** Shared Discover state (desktop and Big Picture): session-cached home, paged browse, item pages, wishlist toggles. */
class DiscoverStore {
  home = $state<DiscoverHome | null>(null);
  homeLoading = $state(false);
  homeError = $state<string | null>(null);
  extraCategories = $state<DiscoverCategory[]>([]);

  route = $state<Route>({ page: "home" });
  // Reactive, so `canGoBack` (the Back button) follows every push and pop. A plain array was
  // invisible to Svelte: the button only updated when something else re-rendered the bar.
  private stack = $state.raw<Route[]>([]);

  // browse
  items = $state<DiscoverItem[]>([]);
  browseQuery = $state<BrowseQuery>({ sort: "trending" });
  browseLoading = $state(false);
  browseError = $state<string | null>(null);
  page = $state(0);
  totalPages = $state<number | null>(null);
  totalResults = $state<number | null>(null);
  private browseSeq = 0;

  // item page
  detail = $state<DiscoverDetail | null>(null);
  detailLoading = $state(false);
  detailError = $state<string | null>(null);
  private detailCache = new Map<string, DiscoverDetail>();
  private detailSeq = 0;

  /** Feedback overrides for items already on screen (`null` = cleared), keyed by item key. */
  fb = $state<Record<string, DiscoverFeedbackKind | null>>({});

  /** Wishlist state overrides for items already on screen (`null` = removed), keyed by item key. */
  wish = $state<Record<string, number | null>>({});

  get categories(): DiscoverCategory[] {
    return this.home?.categories?.length ? this.home.categories : this.extraCategories;
  }
  get hasMore(): boolean {
    if (this.totalPages != null) return this.page < this.totalPages;
    return this.items.length > 0 && this.page > 0;
  }

  /** Item focused in the Big Picture Discover tab (drives the backdrop). */
  focusedItem = $state<DiscoverItem | null>(null);

  /** Finds an item already loaded (home sections, browse results, open detail and its similar items). */
  find(key: string): DiscoverItem | null {
    for (const s of this.home?.sections ?? []) for (const i of s.items) if (i.key === key) return i;
    for (const i of this.items) if (i.key === key) return i;
    if (this.detail?.item.key === key) return this.detail.item;
    return this.detail?.similar?.find((i) => i.key === key) ?? null;
  }

  wishlistId(it: DiscoverItem): number | null {
    return it.key in this.wish ? this.wish[it.key] : (it.wishlist_id ?? null);
  }

  // ---- home ----
  async loadHome(force = false) {
    if (this.homeLoading || (this.home && !force)) return;
    this.homeLoading = true;
    this.homeError = null;
    try {
      this.home = await api.discoverHome();
      if (force) this.wish = {};
    } catch (e) {
      this.homeError = errMsg(e);
    } finally {
      this.homeLoading = false;
    }
  }
  async ensureCategories() {
    if (this.categories.length) return;
    try { this.extraCategories = await api.discoverCategories(); } catch { /* chips are optional */ }
  }

  // ---- routing (desktop) ----
  private push(r: Route) {
    this.stack = [...this.stack, r].slice(-40);
  }
  go(r: Route) {
    this.push(this.route);
    this.apply(r);
  }
  back(): boolean {
    const prev = this.stack[this.stack.length - 1];
    if (!prev) return false;
    this.stack = this.stack.slice(0, -1);
    this.apply(prev, true);
    return true;
  }
  get canGoBack() { return this.stack.length > 0; }
  reset() { this.stack = []; this.route = { page: "home" }; }
  private apply(r: Route, restoring = false) {
    this.route = r;
    if (r.page === "browse") void this.browse(r.query, false, restoring);
    else if (r.page === "item") void this.loadItem(r.key);
  }
  openBrowse(query: BrowseQuery) {
    const next = { sort: "trending", ...query };
    if (this.route.page === "browse") { this.push(this.route); this.route = { page: "browse", query: next }; void this.browse(next); }
    else this.go({ page: "browse", query: next });
  }
  /** Changes the filters of the open browse page in place (no new history entry). */
  updateBrowse(patch: BrowseQuery) {
    const q = { ...this.browseQuery, ...patch, page: null };
    this.route = { page: "browse", query: q };
    void this.browse(q);
  }
  openItem(it: DiscoverItem) {
    if (this.route.page === "item" && this.route.key === it.key) return;
    this.go({ page: "item", key: it.key, hint: it });
  }

  // ---- browse ----
  async browse(query: BrowseQuery, append = false, _restoring = false) {
    const seq = ++this.browseSeq;
    const page = append ? this.page + 1 : 1;
    if (!append) { this.browseQuery = { ...query }; this.items = []; this.totalPages = null; this.totalResults = null; this.page = 0; }
    this.browseLoading = true;
    this.browseError = null;
    try {
      const res = await api.discoverBrowse({ ...query, q: query.q?.trim() || null, page });
      if (seq !== this.browseSeq) return;
      const seen = new Set(this.items.map((i) => i.key));
      this.items = append ? [...this.items, ...res.items.filter((i) => !seen.has(i.key))] : res.items;
      this.page = res.page || page;
      this.totalPages = res.total_pages;
      this.totalResults = res.total_results;
    } catch (e) {
      if (seq !== this.browseSeq) return;
      this.browseError = errMsg(e);
    } finally {
      if (seq === this.browseSeq) this.browseLoading = false;
    }
  }
  loadMore() {
    if (this.browseLoading || this.browseError || !this.hasMore) return;
    void this.browse(this.browseQuery, true);
  }

  // ---- item ----
  async loadItem(key: string, force = false) {
    const seq = ++this.detailSeq;
    this.detailError = null;
    const cached = this.detailCache.get(key);
    if (cached && !force) { this.detail = cached; this.detailLoading = false; return; }
    this.detail = null;
    this.detailLoading = true;
    try {
      const d = await api.discoverItem(key);
      if (seq !== this.detailSeq) return;
      this.detailCache.set(key, d);
      this.detail = d;
    } catch (e) {
      if (seq !== this.detailSeq) return;
      this.detailError = errMsg(e);
    } finally {
      if (seq === this.detailSeq) this.detailLoading = false;
    }
  }

  // ---- wishlist ----
  feedbackOf(it: DiscoverItem): DiscoverFeedbackKind | null {
    return it.key in this.fb ? this.fb[it.key] : (it.feedback ?? null);
  }

  /** "Not interested" hides the game from Discover (from the next load; on screen it can be
   *  undone), "More like this" steers "Recommended for you". */
  async setFeedback(it: DiscoverItem, kind: DiscoverFeedbackKind) {
    try {
      await api.discoverFeedbackSet(it.key, { kind, title: it.title, genres: it.genres ?? [] });
      this.fb[it.key] = kind;
      store.toast("info", kind === "not_interested" ? `${it.title} won't be suggested again` : `More games like ${it.title} will be suggested`);
    } catch (e) {
      store.fail(e);
    }
  }

  async clearFeedback(it: DiscoverItem) {
    try {
      await api.discoverFeedbackClear(it.key);
      this.fb[it.key] = null;
    } catch (e) {
      store.fail(e);
    }
  }

  async toggleWishlist(it: DiscoverItem) {
    const wid = this.wishlistId(it);
    try {
      if (wid != null) {
        await api.wishlistRemove(wid);
        this.wish[it.key] = null;
        store.toast("info", `Removed ${it.title} from your wishlist`);
      } else {
        const w = await api.discoverWishlist(it.key);
        this.wish[it.key] = w.id;
        store.toast("success", `Added ${it.title} to your wishlist`);
      }
      void store.loadWishlist();
    } catch (e) {
      store.fail(e);
    }
  }

  /** Opens an owned game in the library (desktop) or its detail (Big Picture handles its own). */
  openOwned(gameId: string) {
    store.selectedId = gameId;
    store.view = "library";
  }
}

export const discover = new DiscoverStore();

export function storeUrl(it: DiscoverItem): string | null {
  return it.stores?.find((s) => s.store === "gog")?.url ?? it.stores?.[0]?.url ?? null;
}
export function storeName(s: string): string {
  return s === "gog" ? "GOG" : s === "steam" ? "Steam" : s === "igdb" ? "IGDB" : s;
}
export function releaseLabel(it: DiscoverItem): string | null {
  if (it.coming_soon) return it.release_date ? `Coming ${fmtDate(it.release_date)}` : "Coming soon";
  return it.release_date ? fmtDate(it.release_date) : (it.release_year ? String(it.release_year) : null);
}
export function fmtDate(iso: string): string {
  const d = new Date(iso + "T00:00:00");
  return isNaN(+d) ? iso : d.toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });
}
