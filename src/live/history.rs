//! A verified native sequence is a proposal. Never learn coordinates,
//! keyboard input, model assertions of success or partial runs.
use super::{routines::Store, semantic::Embedding, Controls, Options, Plan, Window};
use anyhow::{ensure, Context, Result};

#[derive(Default)]
pub(super) struct History {
    store: Option<Store>,
    scope: Option<String>,
    labels: Vec<String>,
    replay: bool,
    similar: bool,
    query: Option<Embedding>,
    recalled: Option<Vec<String>>,
}

impl History {
    pub fn open(options: &Options, window: &impl Window) -> Result<Self> {
        let Some(binary) = &options.jiandu else {
            return Ok(Self::default());
        };
        let scope = window
            .routine_scope()
            .context("cannot identify routine application")?;
        let store = Store::new(
            binary,
            options
                .routines_dir
                .as_deref()
                .context("missing routines directory")?,
            &scope,
            &options.goal,
            options.expect.as_deref().context("missing status")?,
        )?;
        Ok(Self {
            store: Some(store),
            scope: Some(scope),
            ..Self::default()
        })
    }

    pub async fn lookup(&mut self) {
        let Some(store) = &self.store else { return };
        match store.lookup().await {
            Ok(buttons) => self.recalled = buttons,
            Err(_) => {
                self.store = None;
                eprintln!(
                    "Jiandu unavailable or incompatible. Routine reuse and recording disabled."
                );
            }
        }
    }

    async fn suggest(&mut self, options: &Options) -> Result<()> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        let mut choices = store.candidates().await?;
        if choices.is_empty() {
            return Ok(());
        }
        let query = Embedding::for_goal(options).await?;
        let vectors: Vec<_> = choices.iter().map(|(v, _)| v).collect();
        if let Some(index) = query.suggest(&vectors)? {
            self.recalled = Some(choices.swap_remove(index).1);
            self.similar = true;
        }
        self.query = Some(query);
        Ok(())
    }

    pub fn replaying(&self) -> bool {
        self.replay
    }
    pub fn suggested(&self) -> bool {
        self.replay && self.similar
    }

    pub async fn recall(&mut self, controls: &Controls, options: &Options) -> Result<Option<Plan>> {
        if options.similar_routines
            && self.recalled.is_none()
            && self.suggest(options).await.is_err()
        {
            eprintln!("Routine index or MiniLM unavailable. Using exact routines only.");
        }
        let Some(buttons) = self.recalled.take() else {
            return Ok(None);
        };
        let mut plan = Plan::proposed(buttons, usize::from(options.max_steps))?;
        ensure!(
            controls.resolve(plan.pending[0].text())?.is_some(),
            "saved first button missing, rerun without routines to replan"
        );
        if self.similar {
            eprintln!("Similar Jiandu routine for review: {:?}", plan.pending);
        } else {
            eprintln!("Jiandu verified routine proposed: {:?}", plan.pending);
        }
        self.replay = true;
        plan.direct = true;
        Ok(Some(plan))
    }

    pub fn check_scope(&self, window: &impl Window) -> Result<()> {
        ensure!(
            self.scope.is_none() || self.scope == window.routine_scope(),
            "routine application changed"
        );
        Ok(())
    }

    pub fn disable_recording(&mut self) {
        self.store = None;
    }

    pub fn applied(&mut self, label: Option<&str>) {
        if self.store.is_none() || self.replay {
            return;
        }
        if let Some(name) = label {
            self.labels.push(name.to_owned());
        } else {
            self.store = None;
        }
    }

    pub async fn verified(&self, window: &impl Window, options: &Options) {
        let Some(store) = &self.store else { return };
        if self.replay
            || self.labels.is_empty()
            || self.check_scope(window).is_err()
            || self.recalled.as_ref() == Some(&self.labels)
        {
            return;
        }
        // An empty index never needs to load the encoder before the first
        // proposal. Compute the optional vector only after native proof.
        let current = if options.similar_routines && self.query.is_none() {
            Embedding::for_goal(options).await.ok()
        } else {
            None
        };
        let embedding = self.query.as_ref().or(current.as_ref());
        if store.save(&self.labels, embedding).await.is_ok() {
            eprintln!("Saved verified button routine in Jiandu.");
            if options.similar_routines && embedding.is_none() {
                eprintln!("MiniLM unavailable for this goal. Saved for exact matches only.");
            }
        } else {
            eprintln!("Verified task, but unable to save this routine in Jiandu.");
        }
    }
}
