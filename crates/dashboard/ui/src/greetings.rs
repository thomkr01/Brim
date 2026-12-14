//! Greetings page (Community): the settings and the three messages, as the Reaction roles page
//! lays them out. The bot side is `crates/bot/src/greetings.rs`.
use crate::common::*;
use crate::form::Section;
use leptos::prelude::*;

#[component]
pub fn Greetings(guild: String) -> impl IntoView {
    let tab = RwSignal::new("messages");
    let g2 = guild.clone();
    view! {
        <PageTabs tabs=vec![Tab::state("messages", "Messages"), Tab::state("settings", "Settings")]
            active=Signal::derive(move || tab.get().to_string()) on_pick=Callback::new(move |k| tab.set(k)) />
        {move || match tab.get() {
            "settings" => view! { <Section guild=guild.clone() name="greetings".to_string() /> }.into_any(),
            _ => view! { <crate::botmsgs::MessageSwitch guild=g2.clone() keys=vec![("greet.join", "Hi"), ("greet.join_many", "Many joined"), ("greet.leave", "Bye")] /> }.into_any(),
        }}
    }
}
