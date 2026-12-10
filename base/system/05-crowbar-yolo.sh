crowbar_yolo_rule="${CROWBAR_YOLO_ROOT:-}/etc/sudoers.d/90-crowbaros-yolo"
if [ -L "$crowbar_yolo_rule" ]; then
  msg "Removing a link in place of YOLO mode's rule..."
  rm -f "$crowbar_yolo_rule"
elif [ -f "$crowbar_yolo_rule" ] && [ ! -L "$crowbar_yolo_rule" ] && grep -q 'NOTAFTER=' "$crowbar_yolo_rule"; then
  msg "Ending a timed YOLO mode..."
  rm -f "$crowbar_yolo_rule"
fi
unset crowbar_yolo_rule
