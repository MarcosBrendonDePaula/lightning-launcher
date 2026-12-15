//! Loja nativa: vitrine, busca e página do jogo em Slint; só o checkout é a página web.

use super::images::{self, Pixels};
use super::state::{Msg, State};
use super::store;
use crate::epic;
use crate::storefront::{self, Listing, Offer, Product, Search};
use crate::{StoreDetail, StoreItem};
use slint::{Image, Model, VecModel};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Depois disso, voltar à loja recarrega a vitrine (preços e promoções mudam).
const HOME_TTL: Duration = Duration::from_secs(15 * 60);
const ROW_COUNT: u32 = 20;
const SEARCH_COUNT: u32 = 40;
/// De quanto em quanto tempo o resgate automático confere os jogos grátis.
const FREE_CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shape {
    Tall,
    Wide,
}

#[derive(Default)]
pub struct StoreModels {
    pub free: Rc<VecModel<StoreItem>>,
    pub deals: Rc<VecModel<StoreItem>>,
    pub news: Rc<VecModel<StoreItem>>,
    pub results: Rc<VecModel<StoreItem>>,
    pub wishlist: Rc<VecModel<StoreItem>>,
}

#[derive(Default)]
pub struct Storefront {
    pub free: Vec<Offer>,
    pub deals: Vec<Offer>,
    pub news: Vec<Offer>,
    pub results: Vec<Offer>,
    pub wishlist: Vec<Offer>,
    /// Consultas GraphQL em andamento e a que lista cada uma responde.
    pending: HashMap<u64, Listing>,
    images: HashMap<(String, Shape), Image>,
    requested: HashSet<(String, Shape)>,
    pub search: String,
    pub loading: u32,
    pub status: String,
    loaded_at: Option<Instant>,
    /// Jogo aberto na página de detalhes e o que já chegou do CMS.
    pub detail: Option<Offer>,
    pub product: Option<Product>,
    pub product_loading: bool,
    /// Checkout oficial (página web) na frente da loja nativa.
    pub web: bool,
    pub models: StoreModels,
}

impl Storefront {
    fn image(&self, url: &Option<String>, shape: Shape) -> Image {
        url.as_ref().and_then(|u| self.images.get(&(u.clone(), shape)).cloned()).unwrap_or_default()
    }

    fn find(&self, id: &str) -> Option<&Offer> {
        [&self.free, &self.deals, &self.news, &self.results, &self.wishlist].into_iter().flatten().find(|o| o.id == id)
    }
}

impl State {
    fn owned_namespaces(&self) -> HashSet<&str> {
        self.games.iter().map(|g| g.namespace.as_str()).collect()
    }

    fn store_item(&self, offer: &Offer, shape: Shape, owned: &HashSet<&str>) -> StoreItem {
        let url = if shape == Shape::Wide { &offer.wide_image } else { &offer.tall_image };
        StoreItem {
            id: offer.id.clone().into(),
            title: offer.title.clone().into(),
            image: self.storefront.image(url, shape),
            price: offer.price.clone().into(),
            original: offer.original.clone().into(),
            discount: offer.discount,
            badge: offer.promo_date.clone().into(),
            free_now: offer.free_now,
            upcoming: offer.upcoming,
            owned: owned.contains(offer.namespace.as_str()),
            wished: self.settings.wishlist.iter().any(|w| w.id == offer.id),
        }
    }

    /// Refaz as listas da loja na janela (e a página de detalhes).
    pub fn rebuild_store(&self) {
        let owned = self.owned_namespaces();
        let sf = &self.storefront;
        let fill = |model: &VecModel<StoreItem>, offers: &[Offer], shape| {
            let rows: Vec<StoreItem> = offers.iter().map(|o| self.store_item(o, shape, &owned)).collect();
            if model.iter().ne(rows.iter().cloned()) {
                model.set_vec(rows);
            }
        };
        fill(&sf.models.free, &sf.free, Shape::Wide);
        fill(&sf.models.deals, &sf.deals, Shape::Tall);
        fill(&sf.models.news, &sf.news, Shape::Tall);
        fill(&sf.models.results, &sf.results, Shape::Tall);
        fill(&sf.models.wishlist, &sf.wishlist, Shape::Tall);
    }

    pub fn store_detail(&self) -> StoreDetail {
        let sf = &self.storefront;
        let Some(offer) = &sf.detail else { return StoreDetail::default() };
        let owned = self.owned_namespaces();
        let product = sf.product.clone().unwrap_or_default();
        StoreDetail {
            item: self.store_item(offer, Shape::Wide, &owned),
            description: product.description.into(),
            developer: product.developer.into(),
            publisher: product.publisher.into(),
            loading: sf.product_loading,
        }
    }

    // ---------- Navegação ----------

    /// Abre a aba LOJA na versão nativa; carrega a vitrine na primeira vez (ou se velha).
    pub fn open_store(&mut self) {
        self.downloads.page_open = false;
        self.store_open = true;
        self.storefront.web = false;
        if self.storefront.loaded_at.is_none_or(|t| t.elapsed() >= HOME_TTL) {
            self.load_store_home();
        }
    }

    pub fn load_store_home(&mut self) {
        let sf = &mut self.storefront;
        sf.loaded_at = Some(Instant::now());
        sf.status.clear();
        sf.loading += 1;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::StoreFree(storefront::fetch_free_games()));
        });
        for listing in [Listing::Deals, Listing::NewReleases] {
            self.query_listing(listing, ROW_COUNT);
        }
        self.query_wishlist();
    }

    fn query_listing(&mut self, listing: Listing, count: u32) {
        let (query, vars) = storefront::listing_query(&listing, count);
        let id = self.store.graphql(&query, vars);
        self.storefront.pending.insert(id, listing);
        self.storefront.loading += 1;
    }

    fn current_search(&self) -> Search {
        Search { text: self.storefront.search.clone(), sort: self.settings.store_sort.clone(), on_sale: self.settings.store_on_sale }
    }

    pub fn store_search(&mut self, text: &str) {
        let text = text.trim().to_string();
        self.storefront.search = text.clone();
        self.storefront.results.clear();
        // Respostas de buscas anteriores não devem sobrescrever a atual.
        self.storefront.pending.retain(|_, l| !matches!(l, Listing::Search(_)));
        if !text.is_empty() {
            self.query_listing(Listing::Search(self.current_search()), SEARCH_COUNT);
        }
        self.rebuild_store();
    }

    pub fn set_store_sort(&mut self, sort: &str) {
        self.settings.store_sort = sort.to_string();
        self.settings.save();
        let text = self.storefront.search.clone();
        self.store_search(&text);
    }

    pub fn toggle_store_on_sale(&mut self) {
        self.settings.store_on_sale = !self.settings.store_on_sale;
        self.settings.save();
        let text = self.storefront.search.clone();
        self.store_search(&text);
    }

    fn query_wishlist(&mut self) {
        let items: Vec<(String, String)> = self.settings.wishlist.iter().map(|w| (w.namespace.clone(), w.id.clone())).collect();
        if !items.is_empty() {
            self.query_listing(Listing::Wishlist(items), 0);
        }
    }

    /// ♥ na página do jogo: entra ou sai da lista de desejos.
    pub fn toggle_wish(&mut self, id: &str) {
        if let Some(pos) = self.settings.wishlist.iter().position(|w| w.id == id) {
            self.settings.wishlist.remove(pos);
            self.storefront.wishlist.retain(|o| o.id != id);
        } else if let Some(offer) = self.storefront.find(id).cloned() {
            self.settings.wishlist.push(crate::settings::WishEntry {
                id: offer.id.clone(),
                namespace: offer.namespace.clone(),
                title: offer.title.clone(),
                discount: offer.discount,
            });
            self.request_image(offer.tall_image.clone(), Shape::Tall);
            self.storefront.wishlist.push(offer);
        }
        self.settings.save();
        self.rebuild_store();
    }

    pub fn store_open_item(&mut self, id: &str) {
        let Some(offer) = self.storefront.find(id).cloned() else { return };
        self.request_image(offer.wide_image.clone(), Shape::Wide);
        self.storefront.product = None;
        self.storefront.product_loading = offer.slug.is_some();
        if let Some(slug) = offer.slug.clone() {
            let (tx, id) = (self.tx.clone(), offer.id.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Msg::StoreProduct(id, storefront::fetch_product(&slug)));
            });
        }
        self.storefront.detail = Some(offer);
    }

    pub fn store_close_item(&mut self) {
        self.storefront.detail = None;
        self.storefront.product = None;
    }

    /// Abre o checkout oficial já com o jogo no carrinho, entrando na conta pelo código de troca.
    pub fn store_checkout(&mut self, id: &str) {
        let Some(offer) = self.storefront.find(id).cloned() else { return };
        let Some(session) = self.session.clone() else { return };
        self.storefront.web = true;
        let target = offer.purchase_url();
        self.spawn(move || match epic::exchange_code(&session) {
            Ok(code) => Msg::StoreUrl(store::login_url(&code, Some(&target))),
            Err(e) => Msg::Error(e),
        });
    }

    /// Sai do checkout e volta para a loja nativa; a compra pode ter mudado a biblioteca.
    pub fn store_back(&mut self) {
        if self.storefront.web {
            self.storefront.web = false;
            self.refresh_library();
        } else if self.storefront.detail.is_some() {
            self.store_close_item();
        } else {
            self.go_home();
        }
    }

    // ---------- Respostas ----------

    pub fn store_graphql_done(&mut self, id: u64, result: Result<String, String>) {
        let Some(listing) = self.storefront.pending.remove(&id) else { return };
        self.storefront.loading = self.storefront.loading.saturating_sub(1);
        let parsed = if matches!(listing, Listing::Wishlist(_)) {
            result.and_then(|body| storefront::parse_wishlist(&body))
        } else {
            result.and_then(|body| storefront::parse_listing(&body))
        };
        let offers = match parsed {
            Ok(offers) => offers,
            Err(e) => {
                self.storefront.status = e;
                return;
            }
        };
        for o in &offers {
            self.request_image(o.tall_image.clone(), Shape::Tall);
        }
        match listing {
            // Pacotes e itens gratuitos aparecem como "em promoção" sem desconto nenhum.
            Listing::Deals => self.storefront.deals = offers.into_iter().filter(|o| o.discount > 0).collect(),
            Listing::NewReleases => self.storefront.news = offers,
            Listing::Search(search) if search == self.current_search() => self.storefront.results = offers,
            Listing::Search(_) => {}
            Listing::Wishlist(_) => {
                // Avisa uma vez quando um jogo desejado entra em promoção.
                for o in &offers {
                    let Some(entry) = self.settings.wishlist.iter_mut().find(|w| w.id == o.id) else { continue };
                    let newly_on_sale = o.discount > 0 && entry.discount == 0;
                    entry.discount = o.discount;
                    if newly_on_sale {
                        let body = format!("{} está com {}% de desconto: {}", o.title, o.discount, o.price);
                        self.notify("free", "Promoção na sua lista de desejos".into(), body, super::notices::Target::StoreOffer(o.id.clone()));
                    }
                }
                self.settings.save();
                self.storefront.wishlist = offers;
            }
        }
        self.rebuild_store();
    }

    pub fn store_free_done(&mut self, result: Result<Vec<Offer>, String>) {
        self.storefront.loading = self.storefront.loading.saturating_sub(1);
        match result {
            Ok(offers) => {
                for o in &offers {
                    self.request_image(o.wide_image.clone(), Shape::Wide);
                }
                self.storefront.free = offers;
            }
            Err(e) => self.storefront.status = e,
        }
        self.rebuild_store();
    }

    pub fn store_product_done(&mut self, id: String, result: Result<Product, String>) {
        if self.storefront.detail.as_ref().map(|o| o.id.as_str()) != Some(id.as_str()) {
            return;
        }
        self.storefront.product_loading = false;
        match result {
            Ok(p) => self.storefront.product = Some(p),
            Err(e) => self.storefront.status = e,
        }
    }

    pub fn store_image_done(&mut self, url: String, shape: Shape, pixels: Pixels) {
        self.storefront.images.insert((url, shape), Image::from_rgba8(pixels));
        self.rebuild_store();
    }

    /// Baixa (ou lê do cache) e decodifica uma imagem fora da thread da interface.
    fn request_image(&mut self, url: Option<String>, shape: Shape) {
        let Some(url) = url else { return };
        if !self.storefront.requested.insert((url.clone(), shape)) {
            return;
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let (w, h) = if shape == Shape::Wide { (1280, 720) } else { (360, 480) };
            let Some(path) = storefront::cached_image(&url, w, h) else { return };
            let pixels = if shape == Shape::Wide { images::decode_wide(&path) } else { images::decode_tall(&path) };
            if let Some(pixels) = pixels {
                let _ = tx.send(Msg::StoreImage(url, shape, pixels));
            }
        });
    }

    // ---------- Resgate automático dos grátis ----------

    pub fn toggle_auto_claim(&mut self) {
        self.settings.auto_claim_free = !self.settings.auto_claim_free;
        self.settings.save();
        if self.settings.auto_claim_free {
            self.free_checked = None;
            self.check_free_games();
        } else {
            self.status = "Resgate automático dos jogos grátis desligado".into();
        }
    }

    /// Chamado pelo laço da janela e quando a biblioteca chega: confere os grátis se for a hora.
    /// Também é o que avisa dos grátis novos, com ou sem o resgate automático.
    pub fn check_free_games(&mut self) {
        // Sem a biblioteca carregada não dá para saber o que já é seu.
        if self.session.is_none() || self.games.is_empty() {
            return;
        }
        if self.free_checked.is_some_and(|t| t.elapsed() < FREE_CHECK_EVERY) {
            return;
        }
        self.free_checked = Some(Instant::now());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::AutoClaimFree(storefront::fetch_free_games()));
        });
    }

    /// Abre o checkout do primeiro jogo grátis de agora que ainda não está na conta.
    /// Cada oferta só é aberta uma vez; o clique em "Fazer pedido" continua com o usuário.
    pub fn auto_claim_done(&mut self, result: Result<Vec<Offer>, String>) {
        let Ok(offers) = result else { return };
        for o in &offers {
            self.request_image(o.wide_image.clone(), Shape::Wide);
        }
        let owned = self.owned_namespaces();
        let next = offers
            .iter()
            .find(|o| o.free_now && !owned.contains(o.namespace.as_str()) && !self.settings.offered_free.contains(&o.id))
            .cloned();
        // Avisa (uma vez) de cada grátis novo que ainda não é seu.
        let fresh: Vec<Offer> = offers
            .iter()
            .filter(|o| o.free_now && !owned.contains(o.namespace.as_str()) && !self.settings.notified_free.contains(&o.id))
            .cloned()
            .collect();
        self.storefront.free = offers;
        self.rebuild_store();
        for o in &fresh {
            self.settings.notified_free.insert(o.id.clone());
            self.notify("free", "Jogo grátis na Epic".into(), format!("{} — {}", o.title, o.promo_date), super::notices::Target::StoreOffer(o.id.clone()));
        }
        if !fresh.is_empty() {
            self.settings.save();
        }
        if !self.settings.auto_claim_free {
            return;
        }
        let Some(offer) = next else { return };
        self.settings.offered_free.insert(offer.id.clone());
        self.settings.save();
        self.store_open = true;
        self.store_checkout(&offer.id);
        self.status = format!("{} está grátis: confirme o pedido na loja para resgatar", offer.title);
    }
}
