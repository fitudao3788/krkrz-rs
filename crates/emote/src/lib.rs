//! `emoteplayer.dll` の代わり。E-mote のモデルを動かして描く `Motion` クラス群。

mod model;
mod player;
mod render;
mod worker;

use std::{cell::RefCell, rc::Rc};

use krkrz_core::extension::{Plugin, run_script};
use krkrz_tjs2::{ClassBuilder, Native, Object, Result, Value};

use model::Model;

/// 読み込んだモデルの置き場。
#[derive(Default)]
pub struct ResourceManager {
    models: RefCell<Vec<(String, Rc<Model>)>>,
}

impl Native for ResourceManager {}

impl ResourceManager {
    fn load(&self, name: &str) -> Result<Rc<Model>> {
        let model = Model::open(name)?;
        self.models.borrow_mut().push((name.into(), model.clone()));
        Ok(model)
    }

    /// 同じモデルを複数回読み込んだときは、先に読み込んだものを 1 つ外す。
    fn unload(&self, name: &str) {
        let mut models = self.models.borrow_mut();
        if let Some(index) = models.iter().position(|(loaded, _)| loaded == name) {
            models.remove(index);
        }
    }

    /// 読み込まれているすべてのモデルを合わせたもの。頭と体、動きは、別のモデルに分かれていることがある。
    fn joined(&self) -> Result<Rc<Model>> {
        Model::join(&self.models.borrow())
    }

    /// スクリプトに渡した `metadata` の持ち主。
    fn find_by_metadata(&self, metadata: &Object) -> Option<Rc<Model>> {
        let owns = |model: &Model| {
            let owned = model
                .description()
                .as_object()
                .and_then(|description| description.get("metadata").ok());
            owned.as_ref().and_then(Value::as_object) == Some(metadata)
        };
        self.models
            .borrow()
            .iter()
            .find(|(_, model)| owns(model))
            .map(|(_, model)| model.clone())
    }
}

fn resource_manager() -> Object {
    ClassBuilder::new("ResourceManager", |object| {
        object.attach(Rc::new(ResourceManager::default()))
    })
    .constructor(|_| Ok(Value::Void))
    .method("load", |call| {
        Ok(call
            .native::<ResourceManager>()?
            .load(&call.get::<String>(0)?)?
            .description())
    })
    .method("unload", |call| {
        call.native::<ResourceManager>()?.unload(&call.get::<String>(0)?);
        Ok(Value::Void)
    })
    // 使われていないモデルは残していない。
    .method("clearCache", |_| Ok(Value::Void))
    .build()
}

/// ゲームを動かすスレッドで呼ぶ。`keys` は、モデルを開く鍵の候補。
pub fn plugin(keys: Vec<u32>) -> Plugin {
    model::set_keys(keys);
    Plugin {
        name: "emoteplayer",
        register: Box::new(register),
    }
}

fn register(global: &Object) -> Result<()> {
    let motion = ClassBuilder::new("Motion", |_| {})
        .constant("PlayFlagForce", 1)
        .constant("MaskModeStencil", 0)
        .constant("MaskModeAlpha", 1)
        .static_property("enableD3D", |_| Ok(true.into()), Some(|_| Ok(Value::Void)))
        .register(global);
    motion.define("ResourceManager", resource_manager().into());
    motion.define("EmotePlayer", player::class().into());
    motion.define("Player", player::motion_class().into());
    run_script(include_str!("motion.tjs"), "motion_adaptor.tjs")?;
    // スクリプトは `instanceof "D3DAdaptor"` で見分けるので、クラスは本来の名前で定義する。
    for name in ["SeparateLayerAdaptor", "D3DAdaptor"] {
        motion.define(name, global.get(name)?);
        global.delete_member(&name.into())?;
    }
    Ok(())
}
