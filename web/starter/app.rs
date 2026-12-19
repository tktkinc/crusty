// Save this file while `crusty watch` is running to rebuild the preview.
extern crate web;
use ui::prelude::*;
use web::*;

component! {
    fn Counter(cx, props: { initial: u32 }) {
        let count = cx.use_state(|| props.initial);
        let n = count.get();
        let digits = [n / 1000, n / 100 % 10, n / 10 % 10, n % 10];
        let last = cx.use_ref((digits, [0u8; 4]));
        let mut prev = last.borrow_mut();
        for i in 0..4 {
            if digits[i] != prev.0[i] {
                prev.1[i] = if prev.1[i] == 1 { 2 } else { 1 };
            }
        }
        prev.0 = digits;
        let classes = prev.1.map(|phase| match phase {
            1 => "digit lit-a",
            2 => "digit lit-b",
            _ => "digit",
        });
        drop(prev);

        let (inc, dec) = (count.clone(), count.clone());
        let add = cx.use_callback((), move |()| inc.update(|v| v + 1));
        let sub = cx.use_callback((), move |()| dec.update(|v| v.saturating_sub(1)));
        let reset = cx.use_callback((), move |()| count.set(0));

        jsx! {
            <Section class="counter">
                <Row class="top">
                    <Heading class="brand"><Span class="mark"></Span>"Tally"</Heading>
                    <Button class="reset" disabled={n == 0} on_click={reset}>"Reset"</Button>
                </Row>
                <Output class="digits">
                    <Span class={classes[0]}>{digits[0]}</Span>
                    <Span class={classes[1]}>{digits[1]}</Span>
                    <Span class={classes[2]}>{digits[2]}</Span>
                    <Span class={classes[3]}>{digits[3]}</Span>
                </Output>
                <Div class="controls">
                    <Button class="minus" disabled={n == 0} on_click={sub}>"−"</Button>
                    <Button class="plus" disabled={n == 9999} on_click={add}>"＋ Count"</Button>
                </Div>
            </Section>
        }
    }
}

pub extern "C-unwind" fn start() -> i32 {
    web::run(jsx!(<Counter initial={0} />))
}
