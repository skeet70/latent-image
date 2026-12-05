{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}
-- | Caller cases for replacement/render_adapter/class.rs: every return address the stock images pass to the tree,
-- picker and pane entries is accepted, and any other return address halts the entry.
module Main where

import Data.Aeson (Value, object, (.=))
import qualified Data.ByteString as B
import Data.Word (Word32)
import qualified Emulation.ValuePickerCases as Picker
import FujiAF.JSON (encodeCanonical)
import Numeric (showHex)
import System.Environment (getArgs)
import qualified TreeListCases as Tree

data Entry = TreeEntry | PickerEntry | PaneEntry deriving (Eq, Show)
newtype ReturnAddress = ReturnAddress Word32
data Expectation = Accepted | Halts deriving (Eq, Show)
data CallerCase = CallerCase { caseName :: String, entry :: Entry, caller :: ReturnAddress, expectation :: Expectation }

-- | Return addresses of every `bl` to each entry in images 4 and 5, the plain image and both loaders.
stockCallers :: Entry -> [Word32]
stockCallers TreeEntry = [0x01167a60, 0x0116c058]
stockCallers PickerEntry = [0x01168ce4, 0x01169308, 0x01169a18, 0x0116a1bc, 0x0116a8b4, 0x0116b530, 0x0116b56c, 0x0116c588]
stockCallers PaneEntry = [0x01158184, 0x011586e8, 0x0115880c, 0x01167a14, 0x01168c6c, 0x0116a788]

entryAddress :: Entry -> Word32
entryAddress TreeEntry = 0x01164e1c
entryAddress PickerEntry = 0x01163f2c
entryAddress PaneEntry = 0x011662a0

-- | The bank text the cases pass for `__rb_image_start`/`__rb_image_end`.
bankStart, bankEnd :: Word32
bankStart = 0x00a81be0 + 0x500
bankEnd = 0x00a81be0 + 0xa800

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

cases :: [CallerCase]
cases =
  [ CallerCase ("stock-" ++ show e ++ "-" ++ hex a) e (ReturnAddress a) Accepted | e <- entries, a <- stockCallers e ] ++
  [ CallerCase ("recorded-tree-" ++ Tree.scenarioName c) TreeEntry (ReturnAddress (Tree.returnAddress c)) Accepted | c <- Tree.scenarios ] ++
  [ CallerCase ("recorded-picker-" ++ Picker.pickerName c) PickerEntry (ReturnAddress (Picker.pickerReturnAddress c)) Accepted | c <- Picker.pickerCases ] ++
  [ CallerCase "bank-pane-first" PaneEntry (ReturnAddress bankStart) Accepted
  , CallerCase "bank-pane-last" PaneEntry (ReturnAddress (bankEnd - 4)) Accepted
  , CallerCase "bank-pane-below" PaneEntry (ReturnAddress (bankStart - 4)) Halts
  , CallerCase "bank-pane-end" PaneEntry (ReturnAddress bankEnd) Halts ] ++
  [ CallerCase ("bank-" ++ show e) e (ReturnAddress bankStart) Halts | e <- [TreeEntry, PickerEntry] ] ++
  [ CallerCase ("other-" ++ show e ++ "-" ++ hex a) e (ReturnAddress a) Halts
  | e <- entries, a <- concatMap stockCallers (filter (/= e) entries), a `notElem` stockCallers e ] ++
  [ CallerCase ("near-" ++ show e ++ "-" ++ hex a) e (ReturnAddress a) Halts
  | e <- entries, a <- concat [[c - 4, c + 4] | c <- stockCallers e] ++ [entryAddress e, entryAddress e + 4, 0, 0xffffffff]
  , a `notElem` stockCallers e ]
  where entries = [TreeEntry, PickerEntry, PaneEntry]

rustTest :: Int -> CallerCase -> String
rustTest index c = unlines
  [ "#[test]", "fn caller_case_" ++ show index ++ "() {"
  , "    let caller = ReturnAddress(" ++ show address ++ ");"
  , "    assert_eq!(" ++ call ++ ", " ++ (if expectation c == Accepted then "true" else "false") ++ ", " ++ show (caseName c) ++ ");"
  , "}" ]
  where
    ReturnAddress address = caller c
    call = case entry c of
      TreeEntry -> "caller.tree().is_some()"
      PickerEntry -> "caller.picker().is_some()"
      PaneEntry -> "caller.pane(BankText { start: " ++ show bankStart ++ ", end: " ++ show bankEnd ++ " }).is_some()"

caseJSON :: CallerCase -> Value
caseJSON c = object ["id" .= caseName c, "entry" .= show (entry c), "caller_return" .= address, "expected" .= show (expectation c)]
  where ReturnAddress address = caller c

main :: IO ()
main = do
  args <- getArgs
  case args of
    ["--json", json, "--rust", rust] -> do
      B.writeFile json (encodeCanonical (object ["schema_version" .= (3 :: Int), "cases" .= map caseJSON cases]))
      writeFile rust ("use render_adapter_class::{BankText, ReturnAddress};\n" ++ concat (zipWith rustTest [0 ..] cases))
      putStrLn (show (length cases) ++ " caller cases")
    _ -> fail "usage: render-adapter-class-cases --json OUTPUT.json --rust OUTPUT.rs"
