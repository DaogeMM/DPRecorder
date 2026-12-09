use crate::scene::TEX_ICON_BACK;
use anyhow::Result;
use dps::ext::SafeTexture;
use macroquad::texture::load_texture;

pub struct Icons {
    pub play: SafeTexture,
    // 活动、消息、语言切换都没接线，这三个图标先跟着结构体留着。
    #[allow(dead_code)]
    pub medal: SafeTexture,
    // 资源包 / 设置页的图标：导航栏已由文字承担，图标留着备用。
    #[allow(dead_code)]
    pub respack: SafeTexture,
    #[allow(dead_code)]
    pub msg: SafeTexture,
    #[allow(dead_code)]
    pub settings: SafeTexture,
    pub back: SafeTexture,
    #[allow(dead_code)]
    pub lang: SafeTexture,
    pub download: SafeTexture,
    pub user: SafeTexture,
    pub info: SafeTexture,
    pub delete: SafeTexture,
    pub edit: SafeTexture,
    pub clock: SafeTexture,
    pub homework: SafeTexture,
    pub ldb: SafeTexture,
    pub close: SafeTexture,
    pub search: SafeTexture,
    pub order: SafeTexture,
    pub filter: SafeTexture,
    pub star: SafeTexture,
}

impl Icons {
    pub async fn new() -> Result<Self> {
        Ok(Self {
            play: load_texture("resume.png").await?.into(),
            medal: load_texture("medal.png").await?.into(),
            respack: load_texture("respack.png").await?.into(),
            msg: load_texture("message.png").await?.into(),
            settings: load_texture("settings.png").await?.into(),
            lang: load_texture("language.png").await?.into(),
            back: TEX_ICON_BACK.with(|it| it.borrow().clone().unwrap()),
            download: load_texture("download.png").await?.into(),
            user: load_texture("user.png").await?.into(),
            info: load_texture("info.png").await?.into(),
            delete: load_texture("delete.png").await?.into(),
            edit: load_texture("edit.png").await?.into(),
            clock: load_texture("clock.png").await?.into(),
            homework: load_texture("homework.png").await?.into(),
            ldb: load_texture("leaderboard.png").await?.into(),
            close: load_texture("close.png").await?.into(),
            search: SafeTexture::from(load_texture("search.png").await?).with_mipmap(),
            order: SafeTexture::from(load_texture("order.png").await?).with_mipmap(),
            filter: SafeTexture::from(load_texture("filter.png").await?).with_mipmap(),
            star: SafeTexture::from(load_texture("star.png").await?).with_mipmap(),
        })
    }
}
