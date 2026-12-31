# Suggestions of slv for Elvish. They come from slv itself. Nothing else in the line is ever run.

set edit:completion:arg-completer[slv] = {|@words|
  use str
  var typed = $words[-1]
  var option = ''
  if (and (str:has-prefix $typed -) (str:contains $typed '=')) {
    set option = $typed[..(+ 1 (str:index $typed '='))]
  }
  var answer = [(try { e:slv __complete (all $words[1..]) 2>/dev/null } catch { put ':4' })]
  if (and (== (count $answer) 1) (eq $answer[0] ':0')) {
    edit:complete-filename $typed
  }
  for line $answer[..-1] {
    var name @description = (str:split &max=2 "\t" $line)
    var shown = $name
    # Nobody reads a key, and it can be longer than the window. What comes after it has to fit, too.
    if (str:has-prefix $name SLV_EPK_) {
      var key = [(str:split , $name)][-1]
      set shown = (str:split '' $key | take 60 | str:join '')
    }
    if (> (count $description) 0) { set shown = $shown'  ('$description[0]')' }
    edit:complex-candidate $option$name &display=$shown
  }
}
