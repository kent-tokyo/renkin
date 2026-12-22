//! Scorer, reranker, policy, value-model and generator loading.

use super::args::SearchArgs;
use anyhow::{Result, bail};
use renkin::chem_env;
use renkin::search;

/// Optional ordering models. None of these changes which routes are valid.
pub(crate) struct Models {
    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    pub(crate) nn_scorer: Option<std::sync::Arc<renkin::scorer::nn::TemplateScorer>>,
    pub(crate) reranker: Option<std::sync::Arc<dyn renkin::candidate::CandidateReranker>>,
    pub(crate) reaction_prior: Option<std::sync::Arc<dyn search::ReactionPrior>>,
    pub(crate) value_estimator: Option<std::sync::Arc<dyn search::MoleculeValueEstimator>>,
    pub(crate) retro_generator: Option<std::sync::Arc<dyn renkin::retro_generator::RetroGenerator>>,
}

pub(crate) fn load_models(
    args: &SearchArgs,
    env: &std::sync::Arc<chem_env::ChemEnv>,
    rules: &[chem_env::RetroRule],
    rules_for_selector: &std::sync::Arc<Vec<chem_env::RetroRule>>,
) -> Result<Models> {
    let SearchArgs {
        template_policy_manifest_path,
        template_policy_artifact_path,
        value_model_manifest_path,
        value_model_artifact_path,
        retro_generator_manifest_path,
        retro_generator_artifact_path,
        #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
        scorer_path,
        #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
        scorer_ordering_only,
        #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
        scorer_ordering_blend,
        reranker_model_path,
        reranker_freq_table_path,
        downstream_selector,
        ..
    } = args.clone();
    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    let nn_scorer: Option<std::sync::Arc<renkin::scorer::nn::TemplateScorer>> =
        scorer_path.as_deref().map(|p| {
            let top_k = rules.len();
            let rules_offset = renkin::chem_env::default_rules().len();
            renkin::scorer::nn::TemplateScorer::from_path(p, top_k, rules_offset)
                .map(std::sync::Arc::new)
                .unwrap_or_else(|e| {
                    eprintln!("scorer load error: {e}");
                    std::process::exit(1)
                })
        });
    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    let nn_scorer_for_search = if scorer_ordering_only {
        None
    } else {
        nn_scorer.clone()
    };

    // Issue #101 Task 35: ordering-only candidate reranker. Unlike --scorer
    // above, a problem here never aborts the run -- both flags are opt-in,
    // and the whole point of a staged rollout is that a bad model file or a
    // missing sibling flag degrades to this crate's pre-existing ordering
    // rather than blocking prediction.
    let reranker: Option<std::sync::Arc<dyn renkin::candidate::CandidateReranker>> =
        if downstream_selector {
            if reranker_model_path.is_some() || reranker_freq_table_path.is_some() {
                bail!(
                    "--downstream-selector cannot be combined with \
                     --reranker-model/--reranker-freq-table"
                );
            }
            eprintln!("Loaded ordering-only downstream reachability selector");
            Some(std::sync::Arc::new(
                renkin::candidate::DownstreamReachabilityReranker::new(
                    std::sync::Arc::clone(env),
                    std::sync::Arc::clone(rules_for_selector),
                ),
            ))
        } else {
            match (
                reranker_model_path.as_deref(),
                reranker_freq_table_path.as_deref(),
            ) {
                (Some(model_path), Some(freq_path)) => {
                    match renkin::reranker::RuntimeReranker::from_paths(model_path, freq_path) {
                        Ok(r) => Some(std::sync::Arc::new(r)),
                        Err(e) => {
                            eprintln!(
                                "warning: failed to load --reranker-model/--reranker-freq-table \
                                 ({e:#}); falling back to legacy ordering for this run"
                            );
                            None
                        }
                    }
                }
                (None, None) => None,
                _ => {
                    eprintln!(
                        "warning: --reranker-model and --reranker-freq-table must both be given; \
                         falling back to legacy ordering for this run"
                    );
                    None
                }
            }
        };

    #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
    let reaction_prior: Option<std::sync::Arc<dyn search::ReactionPrior>> = match (
        template_policy_manifest_path.as_deref(),
        template_policy_artifact_path.as_deref(),
    ) {
        (Some(_), _) | (_, Some(_)) if scorer_ordering_only => {
            bail!("--scorer-ordering-only cannot be combined with --template-policy-*")
        }
        (Some(manifest_path), Some(artifact_path)) => {
            let (_, policy) = renkin::template_policy::StaticTemplatePolicy::from_files(
                manifest_path,
                artifact_path,
            )?;
            eprintln!("Loaded ordering-only template policy from {artifact_path}");
            Some(std::sync::Arc::new(search::TemplatePolicyPrior::new(
                policy, &rules,
            )))
        }
        (None, None) if scorer_ordering_only => {
            let scorer = nn_scorer
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("--scorer-ordering-only requires --scorer"))?;
            let policy = renkin::scorer::nn::OnnxTemplatePolicy::new(scorer.clone());
            eprintln!("Loaded ordering-only ONNX template policy from --scorer");
            Some(std::sync::Arc::new(
                search::TemplatePolicyPrior::with_model_weight(
                    std::sync::Arc::new(policy),
                    &rules,
                    scorer_ordering_blend,
                ),
            ))
        }
        (None, None) => None,
        _ => bail!(
            "--template-policy-manifest and --template-policy-artifact must be given together"
        ),
    };

    #[cfg(not(all(not(target_arch = "wasm32"), feature = "nn-scoring")))]
    let reaction_prior: Option<std::sync::Arc<dyn search::ReactionPrior>> = match (
        template_policy_manifest_path.as_deref(),
        template_policy_artifact_path.as_deref(),
    ) {
        (Some(manifest_path), Some(artifact_path)) => {
            let (_, policy) = renkin::template_policy::StaticTemplatePolicy::from_files(
                manifest_path,
                artifact_path,
            )?;
            eprintln!("Loaded ordering-only template policy from {artifact_path}");
            Some(std::sync::Arc::new(search::TemplatePolicyPrior::new(
                policy, rules,
            )))
        }
        (None, None) => None,
        _ => bail!(
            "--template-policy-manifest and --template-policy-artifact must be given together"
        ),
    };

    let value_estimator: Option<std::sync::Arc<dyn search::MoleculeValueEstimator>> = match (
        value_model_manifest_path.as_deref(),
        value_model_artifact_path.as_deref(),
    ) {
        (Some(manifest_path), Some(artifact_path)) => {
            let (_, model) = renkin::static_value_model::StaticValueModel::from_files(
                manifest_path,
                artifact_path,
            )?;
            eprintln!("Loaded hash-pinned value model from {artifact_path}");
            Some(std::sync::Arc::new(
                search::ValueModelEstimatorAdapter::new(model),
            ))
        }
        (None, None) => None,
        _ => bail!("--value-model-manifest and --value-model-artifact must be given together"),
    };

    let retro_generator: Option<std::sync::Arc<dyn renkin::retro_generator::RetroGenerator>> =
        match (
            retro_generator_manifest_path.as_deref(),
            retro_generator_artifact_path.as_deref(),
        ) {
            (Some(manifest_path), Some(artifact_path)) => {
                let (_, generator) =
                    renkin::static_retro_generator::StaticRetroGenerator::from_files(
                        manifest_path,
                        artifact_path,
                    )?;
                eprintln!("Loaded hash-pinned retro generator from {artifact_path}");
                Some(generator)
            }
            (None, None) => None,
            _ => bail!(
                "--retro-generator-manifest and --retro-generator-artifact must be given together"
            ),
        };

    Ok(Models {
        #[cfg(all(not(target_arch = "wasm32"), feature = "nn-scoring"))]
        nn_scorer: nn_scorer_for_search,
        reranker,
        reaction_prior,
        value_estimator,
        retro_generator,
    })
}
