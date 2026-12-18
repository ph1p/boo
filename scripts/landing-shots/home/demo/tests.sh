. "$HOME/demo/lib.sh"; clear
printf "${G}❯${R} cargo test\n"
printf "   ${G}${B}Compiling${R} tidepool v0.4.2 (~/code/tidepool)\n"
printf "    ${G}${B}Finished${R} \`test\` profile [unoptimized + debuginfo] target(s) in 3.84s\n"
printf "     ${G}${B}Running${R} unittests src/lib.rs\n\n"
printf "running 14 tests\n"
for t in lexer::idents lexer::numbers lexer::strings ast::field ast::cmp parser::and parser::or store::segment_ids store::compact store::flush store::reopen query::eval query::limit query::order; do printf "test %-22s ... ${G}ok${R}\n" "$t"; done
printf "\ntest result: ${G}ok${R}. 14 passed; 0 failed; 0 ignored; finished in 0.21s\n\n"
