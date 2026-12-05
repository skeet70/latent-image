{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import ArmElf (Elf, Symbol(..), elfSymbols, parseElf)
import Control.Exception (IOException, displayException, try)
import Control.Monad (unless)
import Control.Monad.Trans.Class (lift)
import Control.Monad.Trans.Except (ExceptT(..), runExceptT)
import Data.Aeson (Value, eitherDecodeStrict', encode, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as L
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe)
import Numeric (readHex)
import Replacement.Saclac.OwnerCompare
import Replacement.Saclac.OwnerLayout
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs, lookupEnv)
import System.Exit (die, exitFailure)
import System.FilePath ((</>))

data Input = Input
  { elfPath :: FilePath, debugPath :: FilePath, snapshotPath :: FilePath, proofPath :: Maybe FilePath }

data Request
  = Compare Input Input String FilePath
  | CapturePlan FilePath String
  | InspectLayout Input String
  | CallbackCells Input String FilePath

type Check = ExceptT String IO

main :: IO ()
main = do
  request <- either die pure . arguments =<< getArgs
  tool <- fromMaybe "llvm-dwarfdump" <$> lookupEnv "OWNER_DWARFDUMP"
  result <- try (runExceptT (run tool request)) :: IO (Either IOException (Either String (Value, Bool)))
  let outcome = either (Left . displayException) id result
      (document, passed) = either (\err -> (object ["verdict" .= ("refused" :: String), "error" .= err], False)) id outcome
  case request of
    Compare _ _ _ output -> do
      createDirectoryIfMissing True output
      L.writeFile (output </> "verdict.json") (encode document <> "\n")
    _ -> L.putStr (encode document <> "\n")
  unless passed exitFailure

run :: FilePath -> Request -> Check (Value, Bool)
run tool request = case request of
  CapturePlan file name -> do
    elf <- loadElf file
    plan <- checked (capturePlan elf name)
    pure (plan, True)
  InspectLayout input name -> do
    staged <- loadElf (elfPath input)
    sidecar <- loadElf (debugPath input)
    layout <- loadLayout tool input name sidecar
    snapshot <- lift (B.readFile (snapshotPath input))
    projected <- checked (snapshotLayout layout snapshot)
    owner <- checked (onlySymbol staged (ownerName layout))
    ready <- checked (onlySymbol staged (readyName layout))
    checked $ unless (symbolSize owner == fromIntegral (ownerSize layout) && symbolSize ready == fromIntegral (readySize layout))
      (Left "diagnostic DWARF disagrees with staged ELF symbol sizes")
    pure (object ["verdict" .= ("unbound_debug_layout" :: String), "layout" .= describeLayout projected owner ready,
      "address_words" .= describeWords staged owner snapshot projected, "fields" .= describeFields projected], True)
  CallbackCells input name cellsPath -> do
    (image, snapshot, receipt) <- loadImage tool input name
    cells <- checked . parseCells =<< lift (B.readFile cellsPath)
    checked (callbackCells image snapshot receipt cells)
  Compare old new name _ -> do
    (a, x, rx) <- loadImage tool old name
    (b, y, ry) <- loadImage tool new name
    case compareOwner a x rx b y ry of
      Left err -> pure (object ["verdict" .= ("refused" :: String), "error" .= err,
        "old_layout_binding" .= bindingSummary a, "new_layout_binding" .= bindingSummary b], False)
      Right result -> pure result

-- | Rows of `owner_offset<TAB>field<TAB>staged_symbols<TAB>target_offset`: a hexadecimal OWNER offset, the
-- dotted field path, comma-separated aliases and a zero target offset.
parseCells :: B.ByteString -> Either String [CallbackCell]
parseCells bytes = case lines (C.unpack bytes) of
  "owner_offset\tfield\tstaged_symbols\ttarget_offset" : rows -> mapM cell (zip [2 :: Int ..] rows)
  _ -> Left "unexpected callback field header"
 where
  cell (n, row) = case splitOn '\t' row of
    ['0' : 'x' : digits, field, symbols, "0"] | [(offset, "")] <- readHex digits ->
      Right (CallbackCell offset (splitOn '.' field) (splitOn ',' symbols))
    _ -> Left ("malformed callback field row " ++ show n)
  splitOn c text = case break (== c) text of
    (token, []) -> [token]
    (token, _ : rest) -> token : splitOn c rest

onlySymbol :: Elf -> String -> Either String Symbol
onlySymbol elf name = case [sym | sym <- elfSymbols elf, symbolName sym == name] of
  [sym] -> Right sym
  _ -> Left ("missing or ambiguous ELF symbol " ++ name)

loadLayout :: FilePath -> Input -> String -> Elf -> Check LayoutRoot
loadLayout tool input name debug = do
  dwarf <- ExceptT (readLayoutDwarf tool (debugPath input))
  checked (layoutRoot name (map symbolName (elfSymbols debug)) dwarf)

loadImage :: FilePath -> Input -> String -> Check (Image, B.ByteString, Receipt)
loadImage tool input name = do
  staged <- loadElf (elfPath input)
  sidecar <- loadElf (debugPath input)
  image <- case proofPath input of
    Nothing -> do
      verified <- checked (verifySections staged sidecar)
      layout <- loadLayout tool input name sidecar
      checked (bindImage verified layout)
    Just path -> do
      transcript <- lift (B.readFile path)
      proof <- checked . eitherDecodeStrict' =<< lift (B.readFile (path ++ ".json"))
      layout <- loadLayout tool input name sidecar
      compiler <- lift (lookupEnv "OWNER_RUSTC")
      bindReleaseImage compiler staged sidecar proof transcript layout
  snapshot <- lift (B.readFile (snapshotPath input))
  receipt <- checked . eitherDecodeStrict' =<< lift (B.readFile (snapshotPath input ++ ".json"))
  pure (image, snapshot, receipt)

loadElf :: FilePath -> Check Elf
loadElf path = checked . parseElf =<< lift (B.readFile path)

checked :: Either String a -> Check a
checked = ExceptT . pure

arguments :: [String] -> Either String Request
arguments argv = case argv of
  "capture-plan" : rest -> do
    opts <- options ["--elf", "--symbol"] [] rest
    pure (CapturePlan (opts M.! "--elf") (opts M.! "--symbol"))
  "inspect-layout" : rest -> do
    opts <- options ["--elf", "--debug", "--snapshot", "--symbol"] [] rest
    pure (InspectLayout (Input (opts M.! "--elf") (opts M.! "--debug") (opts M.! "--snapshot") Nothing) (opts M.! "--symbol"))
  "callback-cells" : rest -> do
    opts <- options ["--elf", "--debug", "--snapshot", "--symbol", "--cells"] ["--release-layout"] rest
    pure (CallbackCells (Input (opts M.! "--elf") (opts M.! "--debug") (opts M.! "--snapshot") (M.lookup "--release-layout" opts))
      (opts M.! "--symbol") (opts M.! "--cells"))
  _ -> do
    opts <- options ["--old-elf", "--old-debug", "--old-snapshot", "--new-elf", "--new-debug", "--new-snapshot", "--symbol", "--output"]
      ["--old-release-layout", "--new-release-layout"] argv
    let input role = Input (opts M.! (role ++ "-elf")) (opts M.! (role ++ "-debug")) (opts M.! (role ++ "-snapshot"))
          (M.lookup (role ++ "-release-layout") opts)
    pure (Compare (input "--old") (input "--new") (opts M.! "--symbol") (opts M.! "--output"))
 where
  options required optional values = do
    pairs <- toPairs values
    let opts = M.fromList pairs
    if length pairs == M.size opts && all (`M.member` opts) required &&
      all (`elem` (required ++ optional)) (M.keys opts) then pure opts else Left usage
  toPairs [] = Right []
  toPairs (key : val : rest) = ((key, val) :) <$> toPairs rest
  toPairs _ = Left usage
  usage = unlines
    [ "owner-compare --old-elf E --old-debug D --old-snapshot S --new-elf E --new-debug D --new-snapshot S --symbol OWNER --output DIR"
    , "  [--old-release-layout TRANSCRIPT] [--new-release-layout TRANSCRIPT]"
    , "  Each release transcript needs a sibling .json receipt with release_elf_sha256, debug_elf_sha256 and release_layout_sha256."
    , "  Primitive tuple layout uses OWNER_RUSTC, bound by the receipt's rustc_sha256."
    , "owner-compare capture-plan --elf E --symbol OWNER"
    , "owner-compare inspect-layout --elf E --debug D --snapshot S --symbol OWNER"
    , "owner-compare callback-cells --elf E --debug D --snapshot S --symbol OWNER --cells TSV [--release-layout TRANSCRIPT]"
    ]
