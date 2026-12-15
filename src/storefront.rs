//! Dados da loja da Epic para a loja nativa do launcher.
//!
//! Jogos grátis e páginas de produto vêm de APIs públicas. Vitrine, busca e preços
//! saem do GraphQL da loja, que só responde de dentro da própria página: a consulta
//! é montada aqui e executada pelo WebView escondido (ver `ui::store`).

use crate::epic::{client, data_dir};
use serde_json::Value;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

const FREE_GAMES: &str = "https://store-site-backend-static.ak.epicgames.com/freeGamesPromotions?locale=pt-BR&country=BR&allowCountries=BR";
const PRODUCT_CMS: &str = "https://store-content.ak.epicgames.com/api/pt-BR/content/products";
const PURCHASE: &str = "https://store.epicgames.com/purchase";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offer {
    pub id: String,
    pub namespace: String,
    pub title: String,
    /// Página do produto na loja e no CMS, quando conhecida.
    pub slug: Option<String>,
    pub tall_image: Option<String>,
    pub wide_image: Option<String>,
    /// Preço final formatado ("R$ 26,99", "Grátis").
    pub price: String,
    /// Preço cheio, só quando há desconto.
    pub original: String,
    pub discount: i32,
    pub free_now: bool,
    pub upcoming: bool,
    /// Fim (grátis agora) ou início (em breve) da promoção, já em texto.
    pub promo_date: String,
}

impl Offer {
    /// Página de compra oficial já com a oferta no carrinho.
    pub fn purchase_url(&self) -> String {
        format!("{PURCHASE}?offers=1-{}-{}", self.namespace, self.id)
    }
}

// ---------- GraphQL (executado pelo WebView) ----------

const ELEMENT_FIELDS: &str = r#"title id namespace keyImages{type url} productSlug urlSlug
offerMappings{pageSlug pageType} catalogNs{mappings(pageType:"productHome"){pageSlug pageType}}
price(country:$country){totalPrice{discountPrice originalPrice fmtPrice(locale:$locale){originalPrice discountPrice}}}"#;

/// Que lista da loja buscar.
#[derive(Clone, Debug, PartialEq)]
pub enum Listing {
    Deals,
    NewReleases,
    Search(Search),
    /// Preços atuais dos jogos da lista de desejos: (namespace, id da oferta).
    Wishlist(Vec<(String, String)>),
}

/// Busca com ordenação e filtro.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Search {
    pub text: String,
    /// "relevancy", "price_asc", "price_desc" ou "new".
    pub sort: String,
    pub on_sale: bool,
}

/// Consulta e variáveis para `Store::graphql`.
pub fn listing_query(listing: &Listing, count: u32) -> (String, Value) {
    if let Listing::Wishlist(items) = listing {
        // Uma consulta só, com um apelido por oferta (w0, w1…).
        let fields: Vec<String> = items
            .iter()
            .enumerate()
            .map(|(i, (ns, id))| format!("w{i}: catalogOffer(namespace:{},id:{}){{{ELEMENT_FIELDS}}}", Value::from(ns.as_str()), Value::from(id.as_str())))
            .collect();
        let query = format!("query wishlist($country:String!,$locale:String){{Catalog{{{}}}}}", fields.join(" "));
        return (query, serde_json::json!({ "country": "BR", "locale": "pt-BR" }));
    }
    let query = format!(
        "query searchStoreQuery($country:String!,$locale:String,$count:Int,$keywords:String,$sortBy:String,$sortDir:String,$onSale:Boolean,$releaseDate:String,$category:String)\
         {{Catalog{{searchStore(country:$country,locale:$locale,count:$count,keywords:$keywords,sortBy:$sortBy,sortDir:$sortDir,onSale:$onSale,releaseDate:$releaseDate,category:$category)\
         {{elements{{{ELEMENT_FIELDS}}} paging{{total}}}}}}}}"
    );
    let mut vars = serde_json::json!({ "country": "BR", "locale": "pt-BR", "count": count, "category": "games/edition/base" });
    match listing {
        Listing::Deals => {
            vars["onSale"] = true.into();
            vars["sortBy"] = "relevancy".into();
            vars["sortDir"] = "DESC".into();
        }
        Listing::NewReleases => {
            vars["sortBy"] = "releaseDate".into();
            vars["sortDir"] = "DESC".into();
            vars["releaseDate"] = format!("[,{}]", iso_now()).into();
        }
        Listing::Search(search) => {
            vars["keywords"] = search.text.clone().into();
            let (by, dir) = match search.sort.as_str() {
                "price_asc" => ("currentPrice", "ASC"),
                "price_desc" => ("currentPrice", "DESC"),
                "new" => ("releaseDate", "DESC"),
                _ => ("relevancy", "DESC"),
            };
            vars["sortBy"] = by.into();
            vars["sortDir"] = dir.into();
            if search.on_sale {
                vars["onSale"] = true.into();
            }
            vars["category"] = "games/edition/base|bundles/games|editors|software/edition/base".into();
        }
        Listing::Wishlist(_) => {}
    }
    (query, vars)
}

/// Resposta da consulta da lista de desejos: uma oferta por apelido.
pub fn parse_wishlist(body: &str) -> Result<Vec<Offer>, String> {
    let json: Value = serde_json::from_str(body).map_err(|e| format!("resposta inválida da loja: {e}"))?;
    let catalog = json["data"]["Catalog"].as_object().ok_or("a loja não devolveu a lista de desejos")?;
    let mut keyed: Vec<(usize, Offer)> = catalog
        .iter()
        .filter_map(|(k, v)| Some((k.trim_start_matches('w').parse().ok()?, offer_from(v)?)))
        .collect();
    keyed.sort_by_key(|(i, _)| *i);
    Ok(keyed.into_iter().map(|(_, o)| o).collect())
}

pub fn parse_listing(body: &str) -> Result<Vec<Offer>, String> {
    let json: Value = serde_json::from_str(body).map_err(|e| format!("resposta inválida da loja: {e}"))?;
    if let Some(err) = json["errors"].as_array().and_then(|e| e.first()) {
        if json["data"]["Catalog"]["searchStore"].is_null() {
            return Err(format!("a loja recusou a consulta: {}", err["message"].as_str().unwrap_or("?")));
        }
    }
    Ok(elements(&json["data"]["Catalog"]["searchStore"]["elements"]))
}

fn elements(list: &Value) -> Vec<Offer> {
    list.as_array().into_iter().flatten().filter_map(offer_from).collect()
}

fn offer_from(e: &Value) -> Option<Offer> {
    let image = |kinds: &[&str]| {
        kinds.iter().find_map(|k| {
            e["keyImages"].as_array()?.iter().find(|i| i["type"] == *k).and_then(|i| i["url"].as_str()).map(str::to_string)
        })
    };
    let total = &e["price"]["totalPrice"];
    let (discount_price, original_price) = (total["discountPrice"].as_i64().unwrap_or(0), total["originalPrice"].as_i64().unwrap_or(0));
    let fmt = &total["fmtPrice"];
    let formatted = |key: &str| fmt[key].as_str().filter(|p| *p != "0").map(str::to_string);
    let price = if discount_price == 0 { "Grátis".to_string() } else { formatted("discountPrice").unwrap_or_default() };
    let discount = if original_price > 0 && discount_price < original_price {
        (((original_price - discount_price) * 100) as f64 / original_price as f64).round() as i32
    } else {
        0
    };
    Some(Offer {
        id: e["id"].as_str()?.to_string(),
        namespace: e["namespace"].as_str()?.to_string(),
        title: e["title"].as_str()?.to_string(),
        slug: slug_of(e),
        tall_image: image(&["OfferImageTall", "Thumbnail", "DieselStoreFrontTall", "CodeRedemption_340x440"]),
        wide_image: image(&["OfferImageWide", "DieselStoreFrontWide", "featuredMedia", "OfferImageTall"]),
        price,
        original: if discount > 0 { formatted("originalPrice").unwrap_or_default() } else { String::new() },
        discount,
        ..Default::default()
    })
}

/// A página do produto pode vir de vários campos, e alguns trazem lixo ("[]", "/home").
fn slug_of(e: &Value) -> Option<String> {
    let mapped = |list: &Value| {
        list.as_array()?
            .iter()
            .find(|m| m["pageType"] == "productHome")
            .and_then(|m| m["pageSlug"].as_str())
            .map(str::to_string)
    };
    [mapped(&e["offerMappings"]), mapped(&e["catalogNs"]["mappings"]), e["productSlug"].as_str().map(str::to_string)]
        .into_iter()
        .flatten()
        .map(|s| s.trim_end_matches("/home").to_string())
        .find(|s| !s.is_empty() && s != "[]" && !s.contains('['))
}

// ---------- Grátis da semana (REST público) ----------

pub fn fetch_free_games() -> Result<Vec<Offer>, String> {
    let json: Value = client()
        .get(FREE_GAMES)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json())
        .map_err(|e| format!("não consegui ver os jogos grátis: {e}"))?;
    Ok(parse_free_games(&json))
}

fn parse_free_games(json: &Value) -> Vec<Offer> {
    let mut out = Vec::new();
    for e in json["data"]["Catalog"]["searchStore"]["elements"].as_array().into_iter().flatten() {
        let promo = |key: &str| {
            e["promotions"][key].as_array()?.first()?["promotionalOffers"]
                .as_array()?
                .iter()
                .find(|p| p["discountSetting"]["discountPercentage"].as_i64() == Some(0))
                .cloned()
        };
        let (current, upcoming) = (promo("promotionalOffers"), promo("upcomingPromotionalOffers"));
        let Some(mut offer) = offer_from(e) else { continue };
        if let Some(p) = current {
            offer.free_now = true;
            offer.promo_date = format!("Grátis até {}", short_date(p["endDate"].as_str().unwrap_or_default()));
        } else if let Some(p) = upcoming {
            offer.upcoming = true;
            offer.promo_date = format!("Grátis a partir de {}", short_date(p["startDate"].as_str().unwrap_or_default()));
        } else {
            continue;
        }
        offer.price = "Grátis".into();
        out.push(offer);
    }
    // Primeiro o que dá para pegar agora.
    out.sort_by_key(|o| !o.free_now);
    out
}

/// "2026-12-17T16:00:00.000Z" -> "17/12".
fn short_date(iso: &str) -> String {
    match (iso.get(8..10), iso.get(5..7)) {
        (Some(d), Some(m)) => format!("{d}/{m}"),
        _ => iso.to_string(),
    }
}

// ---------- Página do produto (CMS público) ----------

#[derive(Clone, Debug, Default)]
pub struct Product {
    pub description: String,
    pub developer: String,
    pub publisher: String,
}

pub fn fetch_product(slug: &str) -> Result<Product, String> {
    // Edições ("jogo--deluxe-edition") não têm página própria no CMS: cai no produto base.
    let base = slug.split("--").next().unwrap_or(slug);
    let candidates = if base != slug { vec![slug, base] } else { vec![slug] };
    let mut last_error = String::new();
    let mut json = None;
    for candidate in candidates {
        match client().get(format!("{PRODUCT_CMS}/{candidate}")).send().and_then(|r| r.error_for_status()).and_then(|r| r.json::<Value>()) {
            Ok(j) => {
                json = Some(j);
                break;
            }
            Err(e) => last_error = e.to_string(),
        }
    }
    let json = json.ok_or_else(|| format!("não consegui abrir a página do jogo: {last_error}"))?;
    let page = json["pages"]
        .as_array()
        .and_then(|p| p.iter().find(|p| p["type"] == "productHome").or_else(|| p.first()))
        .unwrap_or(&Value::Null);
    let about = &page["data"]["about"];
    let text = about["description"].as_str().or_else(|| about["shortDescription"].as_str()).unwrap_or_default();
    Ok(Product {
        description: plain_text(text),
        developer: about["developerAttribution"].as_str().unwrap_or_default().to_string(),
        publisher: about["publisherAttribution"].as_str().unwrap_or_default().to_string(),
    })
}

/// Tira do markdown o que não dá para mostrar num texto simples: imagens, links, títulos, ênfase.
fn plain_text(md: &str) -> String {
    // Primeiro as imagens (que podem estar dentro de links), depois os links viram só o texto.
    let out = replace_brackets(&replace_brackets(md, "![", false), "[", true);
    let lines: Vec<String> = out
        .lines()
        .map(|l| l.trim_start_matches('#').trim().replace("**", "").replace("__", ""))
        .collect();
    // Junta linhas em branco repetidas.
    let mut text = String::new();
    let mut blank = true;
    for line in lines {
        if line.is_empty() {
            if !blank {
                text.push('\n');
            }
            blank = true;
        } else {
            text.push_str(&line);
            text.push('\n');
            blank = false;
        }
    }
    text.trim().to_string()
}

/// Troca cada `<open>texto](url)` pelo texto (ou por nada), deixando o resto como está.
fn replace_brackets(text: &str, open: &str, keep_label: bool) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find(open) {
        out.push_str(&rest[..i]);
        let after_open = &rest[i + open.len()..];
        let parsed = after_open.find("](").and_then(|close| {
            let tail = &after_open[close + 2..];
            tail.find(')').map(|end| (&after_open[..close], &tail[end + 1..]))
        });
        match parsed {
            Some((label, tail)) => {
                if keep_label {
                    out.push_str(label);
                }
                rest = tail;
            }
            None => {
                out.push_str(open);
                rest = after_open;
            }
        }
    }
    out.push_str(rest);
    out
}

// ---------- Imagens ----------

/// Baixa uma imagem da CDN já redimensionada e guarda no disco; devolve o caminho.
pub fn cached_image(url: &str, width: u32, height: u32) -> Option<PathBuf> {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (url, width, height).hash(&mut h);
    let dir = data_dir().join("store-cache");
    let path = dir.join(format!("{:016x}.img", h.finish()));
    if path.exists() {
        return Some(path);
    }
    let sep = if url.contains('?') { '&' } else { '?' };
    let sized = format!("{url}{sep}w={width}&h={height}&resize=1&quality=medium");
    let bytes = client().get(sized).send().and_then(|r| r.error_for_status()).and_then(|r| r.bytes()).ok()?;
    std::fs::create_dir_all(&dir).ok()?;
    std::fs::write(&path, &bytes).ok()?;
    Some(path)
}

fn iso_now() -> String {
    // Data UTC sem depender de bibliotecas: dias desde 1970 -> ano/mês/dia.
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_listing_with_discount_and_slug() {
        let body = r#"{"data":{"Catalog":{"searchStore":{"elements":[
            {"title":"Jogo","id":"o1","namespace":"ns","keyImages":[{"type":"OfferImageTall","url":"https://cdn/t.jpg"}],
             "productSlug":"[]","offerMappings":[{"pageSlug":"jogo-legal","pageType":"productHome"}],
             "price":{"totalPrice":{"discountPrice":1349,"originalPrice":2699,"fmtPrice":{"originalPrice":"R$ 26,99","discountPrice":"R$ 13,49"}}}},
            {"title":"Grátis","id":"o2","namespace":"ns2","keyImages":[],"productSlug":"gratis/home",
             "price":{"totalPrice":{"discountPrice":0,"originalPrice":0,"fmtPrice":{"originalPrice":"0","discountPrice":"0"}}}}
        ]}}}}"#;
        let offers = parse_listing(body).unwrap();
        assert_eq!(offers[0].slug.as_deref(), Some("jogo-legal"));
        assert_eq!((offers[0].price.as_str(), offers[0].original.as_str(), offers[0].discount), ("R$ 13,49", "R$ 26,99", 50));
        assert_eq!(offers[0].tall_image.as_deref(), Some("https://cdn/t.jpg"));
        assert_eq!((offers[1].price.as_str(), offers[1].slug.as_deref()), ("Grátis", Some("gratis")));
        assert_eq!(offers[0].purchase_url(), "https://store.epicgames.com/purchase?offers=1-ns-o1");
    }

    #[test]
    fn free_games_split_current_and_upcoming() {
        let json: Value = serde_json::from_str(r#"{"data":{"Catalog":{"searchStore":{"elements":[
            {"title":"Depois","id":"a","namespace":"n","keyImages":[],"price":{"totalPrice":{"discountPrice":0,"originalPrice":0,"fmtPrice":{}}},
             "promotions":{"promotionalOffers":[],"upcomingPromotionalOffers":[{"promotionalOffers":[{"startDate":"2026-12-17T16:00:00.000Z","endDate":"2026-12-24T16:00:00.000Z","discountSetting":{"discountPercentage":0}}]}]}},
            {"title":"Agora","id":"b","namespace":"n","keyImages":[],"price":{"totalPrice":{"discountPrice":0,"originalPrice":5999,"fmtPrice":{}}},
             "promotions":{"promotionalOffers":[{"promotionalOffers":[{"startDate":"2026-12-10T16:00:00.000Z","endDate":"2026-12-17T16:00:00.000Z","discountSetting":{"discountPercentage":0}}]}]}},
            {"title":"Sem promo","id":"c","namespace":"n","keyImages":[],"promotions":null}
        ]}}}}"#).unwrap();
        let free = parse_free_games(&json);
        assert_eq!(free.len(), 2);
        assert!(free[0].free_now && free[0].title == "Agora" && free[0].promo_date == "Grátis até 17/12");
        assert!(free[1].upcoming && free[1].promo_date == "Grátis a partir de 17/12");
    }

    #[test]
    fn markdown_becomes_plain_text() {
        let md = "[![Vbucks](https://x/img.png)](/discover)\n\n## Título\n\nTudo **que** você [ama](https://a), direto!\n\n\n![img](u)\nFim";
        assert_eq!(plain_text(md), "Título\n\nTudo que você ama, direto!\n\nFim");
    }

    #[test]
    fn wishlist_query_and_parse() {
        let (q, _) = listing_query(&Listing::Wishlist(vec![("ns1".into(), "o1".into()), ("ns2".into(), "o2".into())]), 0);
        assert!(q.contains(r#"w0: catalogOffer(namespace:"ns1",id:"o1")"#) && q.contains("w1: catalogOffer"));
        let body = r#"{"data":{"Catalog":{"w1":{"title":"B","id":"o2","namespace":"ns2","keyImages":[],"price":{"totalPrice":{"discountPrice":500,"originalPrice":1000,"fmtPrice":{"originalPrice":"R$ 10,00","discountPrice":"R$ 5,00"}}}},
            "w0":{"title":"A","id":"o1","namespace":"ns1","keyImages":[],"price":{"totalPrice":{"discountPrice":1000,"originalPrice":1000,"fmtPrice":{"originalPrice":"R$ 10,00","discountPrice":"R$ 10,00"}}}}}}}"#;
        let offers = parse_wishlist(body).unwrap();
        assert_eq!((offers[0].title.as_str(), offers[1].title.as_str(), offers[1].discount), ("A", "B", 50));
    }

    #[test]
    fn iso_now_is_well_formed() {
        let now = iso_now();
        assert_eq!(now.len(), 24);
        assert!(now.starts_with("20") && now.ends_with(".000Z"));
    }
}
