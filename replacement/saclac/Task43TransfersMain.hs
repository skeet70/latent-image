{-# LANGUAGE OverloadedStrings #-}
-- | Binds the declared task-43 transfer rows to this link's driver stack inventory and renders their evidence.
--
-- A row names its site by function, instruction word and occurrence among that function's sites with that
-- word, sorted by offset; every such site needs a row. When the site's transfer register value can be
-- computed backwards from the site, through literal loads, moves and immediate arithmetic, it must be the
-- address of one of the row's targets; a row with `loads_target` requires that value. In a group of
-- same-word sites whose rows declare different targets, at most one row may bind a site whose value cannot
-- be computed.
--
-- Evidence placeholders: {site} the site address; {literal} the address of the literal the producer loads;
-- {target:N} the address of owned target N; {slot:N} the one data word holding owned target N's address,
-- and {slot:N-K} that address less K; {slots:N} every data word holding it, joined by "/"; {join} the last
-- branch target at or before the site in its function.
module Main (main) where

import qualified A32
import qualified ArmElf as E
import Control.Monad (forM, forM_, unless, when)
import qualified Data.Aeson as J
import Data.Aeson ((.!=), (.:), (.:?), (.=))
import qualified Data.Aeson.Types as J
import Data.Bits (complement, shiftL, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.List (intercalate, sortOn)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (readHex, showHex)
import System.Environment (getArgs)
import System.Exit (die)
import Text.Read (readMaybe)

data Site = Site {siteAddress :: Word32, siteOffset :: Word32, siteRegister :: Int, siteSymbol :: String, siteWord :: Word32}

data Target = Owned String | Retained Word32 deriving (Eq, Ord)

data Row = Row
  { rowSymbol :: String
  , rowWord :: Word32
  , rowOccurrence :: Int
  , rowLoadsTarget :: Bool
  , rowEvidence :: String
  , rowTargets :: [Target]
  }

-- | A value the transfer register holds at the site, and the literal it was loaded from.
data Produced = Produced {producedValue :: Word32, producedLiteral :: Maybe Word32}

main :: IO ()
main = getArgs >>= \args -> case args of
  ["bind", elfPath, inventoryPath, declarationPath, output] -> do
    (elf, sites) <- load elfPath inventoryPath
    rows <- decode declarationPath (J.withObject "transfer declaration" (\o -> o .: "sites" >>= mapM parseRow))
    bound <- either die pure (bind elf sites rows)
    L.writeFile output (J.encode bound)
  ["describe", elfPath, inventoryPath] -> do
    (elf, sites) <- load elfPath inventoryPath
    forM_ sites $ \site -> putStrLn $ concat
      [ hex (siteAddress site), "\t", siteSymbol site, "\t", hex (siteWord site), "\tr", show (siteRegister site), "\t"
      , maybe "unresolved" (\p -> hex (producedValue p) ++ maybe "" (\at -> "\tliteral " ++ hex at) (producedLiteral p)) (produce elf site) ]
  _ -> die "usage: task43-transfers bind ELF INVENTORY_JSON DECLARATION_JSON OUTPUT_JSON | task43-transfers describe ELF INVENTORY_JSON"

load :: FilePath -> FilePath -> IO (E.Elf, [Site])
load elfPath inventoryPath = do
  elf <- either die pure . E.parseElf =<< B.readFile elfPath
  sites <- decode inventoryPath (J.withObject "stack inventory" (\o -> o .: "sites" >>= mapM parseSite))
  pure (elf, sites)

decode :: FilePath -> (J.Value -> J.Parser a) -> IO a
decode path parser = do
  bytes <- B.readFile path
  either (die . ((path ++ ": ") ++)) pure (J.eitherDecodeStrict' bytes >>= J.parseEither parser)

parseSite :: J.Value -> J.Parser Site
parseSite = J.withObject "inventory site" $ \o -> do
  register <- o .: "register"
  number <- case register of
    'r' : digits | Just n <- readMaybe digits -> pure n
    _ -> fail ("unexpected register " ++ register)
  Site <$> o .: "address" <*> o .: "offset" <*> pure number <*> o .: "symbol" <*> o .: "word"

parseRow :: J.Value -> J.Parser Row
parseRow = J.withObject "transfer row" $ \o ->
  Row <$> o .: "symbol" <*> o .: "word" <*> o .: "occurrence" <*> o .:? "loads_target" .!= False <*> o .: "evidence" <*> (o .: "targets" >>= mapM target)
 where
  target = J.withObject "transfer target" $ \o -> do
    owned <- o .:? "owned"
    retained <- o .:? "retained"
    case (owned, retained) of
      (Just name, Nothing) -> pure (Owned name)
      (Nothing, Just address) -> pure (Retained address)
      _ -> fail "a transfer target needs exactly one owned symbol or retained address"

bind :: E.Elf -> [Site] -> [Row] -> Either String [J.Value]
bind elf sites rows = do
  let functions = M.fromListWith (++) [(E.symbolName s, [s]) | s <- E.elfSymbols elf, E.symbolKind s == E.FunctionSymbol, E.symbolSize s > 0]
      groups = M.fromListWith (flip (++)) [((rowSymbol row, rowWord row), [row]) | row <- rows]
      address (Retained value) = Right value
      address (Owned name) = E.symbolValue <$> function name
      function name = case M.findWithDefault [] name functions of
        [s] -> Right s
        [] -> Left ("transfer table function " ++ name ++ " is not in the link")
        found -> Left ("transfer table function " ++ name ++ " has " ++ show (length found) ++ " symbol rows in the link")
  bound <- forM rows $ \row -> do
    owner <- function (rowSymbol row)
    let candidates = sortOn siteOffset [site | site <- sites, siteSymbol site == rowSymbol row, siteWord site == rowWord row]
        described = "transfer table function " ++ rowSymbol row ++ " word " ++ hex (rowWord row)
    when (null candidates) (Left ("transfer table function " ++ rowSymbol row ++ " has no transfer word " ++ hex (rowWord row) ++ " in the link"))
    site <- case drop (rowOccurrence row) candidates of
      site : _ | rowOccurrence row >= 0 -> Right site
      _ -> Left (described ++ " has " ++ show (length candidates) ++ " sites, not occurrence " ++ show (rowOccurrence row))
    targets <- mapM address (rowTargets row)
    let produced = produce elf site
        at = described ++ " occurrence " ++ show (rowOccurrence row) ++ " at " ++ hex (siteAddress site)
    case produced of
      Just p | producedValue p `notElem` targets -> Left (at ++ " loads " ++ hex (producedValue p) ++ ", which is none of its declared targets")
      Nothing | rowLoadsTarget row -> Left (at ++ " loads no value computable from the link, and the row requires one of its targets")
      _ -> Right ()
    evidence <- render elf functions owner site produced row
    pure ((rowSymbol row, rowWord row), (siteAddress site, produced), J.object ["offset" .= siteOffset site, "evidence" .= evidence])
  forM_ (M.toList groups) $ \(key@(name, word), group) -> do
    let present = length [() | site <- sites, siteSymbol site == name, siteWord site == word]
    unless (present == length group)
      (Left ("transfer table function " ++ name ++ " has " ++ show present ++ " sites with word " ++ hex word ++ " in the link, and the table declares " ++ show (length group)))
    when (S.size (S.fromList (map rowTargets group)) > 1 && length [() | (k, (_, Nothing), _) <- bound, k == key] > 1)
      (Left ("transfer table function " ++ name ++ " word " ++ hex word ++ " has rows with different targets, and more than one binds a site whose loaded value cannot be computed"))
  let addresses = [a | (_, (a, _), _) <- bound]
  unless (S.size (S.fromList addresses) == length addresses) (Left "two transfer rows bind the same site")
  pure [value | (_, _, value) <- bound]

render :: E.Elf -> M.Map String [E.Symbol] -> E.Symbol -> Site -> Maybe Produced -> Row -> Either String String
render elf functions owner site produced row = go (rowEvidence row)
 where
  go text = case break (== '{') text of
    (plain, []) -> Right plain
    (plain, _ : rest) -> case break (== '}') rest of
      (name, _ : after) -> do
        value <- placeholder name
        ((plain ++ value) ++) <$> go after
      _ -> Left ("unterminated evidence placeholder for " ++ rowSymbol row)
  explain name reason = Left ("evidence placeholder {" ++ name ++ "} for " ++ rowSymbol row ++ " at " ++ hex (siteAddress site) ++ ": " ++ reason)
  placeholder name = case break (== ':') name of
    ("site", "") -> Right (hex (siteAddress site))
    ("literal", "") -> maybe (explain name "the producer loads no literal") (Right . hex) (produced >>= producedLiteral)
    ("join", "") -> case [target | (address, word) <- code, A32.Branch _ False target <- [A32.decode address word], target >= E.symbolValue owner, target <= siteAddress site] of
      [] -> explain name "no branch target precedes the site"
      targets -> Right (hex (maximum targets))
    ("target", ':' : index) -> hex <$> ownedAddress name index
    ("slots", ':' : index) -> do
      address <- ownedAddress name index
      case slots address of
        [] -> explain name ("no data word holds " ++ hex address)
        found -> Right (intercalate "/" (map hex found))
    ("slot", ':' : spec) -> do
      let (index, less) = break (== '-') spec
      address <- ownedAddress name index
      slot <- case slots address of
        [slot] -> Right slot
        found -> explain name (show (length found) ++ " data words hold " ++ hex address)
      case less of
        "" -> Right (hex slot)
        '-' : amount | Just k <- number amount -> Right (hex (slot - k))
        _ -> explain name "unreadable slot offset"
    _ -> explain name "unknown placeholder"
  ownedAddress name index = case readMaybe index >>= \n -> lookup n (zip [0 :: Int ..] (rowTargets row)) of
    Just (Owned symbol) -> case M.findWithDefault [] symbol functions of
      [s] -> Right (E.symbolValue s)
      found -> explain name ("owned target " ++ symbol ++ " has " ++ show (length found) ++ " symbol rows")
    _ -> explain name "not an owned target index"
  code = [(address, word) | address <- [E.symbolValue owner, E.symbolValue owner + 4 .. E.symbolValue owner + E.symbolSize owner - 4], Just word <- [E.wordAt elf address]]
  slots address =
    [ E.sectionAddress section + fromIntegral offset
    | section <- E.elfSections elf, E.sectionAllocated section, not (E.sectionExecutable section), E.sectionType section == 1
    , let bytes = B.take (fromIntegral (E.sectionSize section)) (B.drop (fromIntegral (E.sectionOffset section)) (E.elfBytes elf))
    , offset <- [0, 4 .. B.length bytes - 4], (E.sectionAddress section + fromIntegral offset) .&. 3 == 0
    , sum [fromIntegral (B.index bytes (offset + n)) `shiftL` (8 * n) | n <- [0 .. 3]] == address ]
  number ('0' : 'x' : digits) | [(n, "")] <- readHex digits = Just n
  number digits = readMaybe digits

-- | The value the site's transfer register holds, found by walking back from the site within its function.
produce :: E.Elf -> Site -> Maybe Produced
produce elf site = solve (10 :: Int) (siteAddress site - 4) (siteRegister site)
 where
  start = siteAddress site - siteOffset site
  solve depth at register
    | depth < 0 || at < start = Nothing
    | otherwise = do
        word <- E.wordAt elf at
        let instruction = A32.decode at word
            continue = solve depth (at - 4) register
            clobbered = register < 4 || register == 12 || register == 14
        case instruction of
          A32.Branch _ True _ -> if clobbered then Nothing else continue
          A32.BranchExchange _ True _ -> if clobbered then Nothing else continue
          A32.Branch cond False _ -> if always cond then Nothing else continue
          A32.BranchExchange cond False _ -> if always cond then Nothing else continue
          _ | not (writes register instruction) -> continue
            | not (always (condition instruction)) -> Nothing
            | otherwise -> value depth at instruction
  value depth at instruction = case instruction of
    A32.MoveWide _ _ v -> plain v
    A32.MoveTop _ (A32.Reg rd) v -> (\low -> low {producedValue = (v `shiftL` 16) .|. (producedValue low .&. 0xffff)}) <$> solve (depth - 1) (at - 4) rd
    A32.DataProcessing _ A32.MOV _ _ _ (A32.Immediate v) -> plain v
    A32.DataProcessing _ A32.MVN _ _ _ (A32.Immediate v) -> plain (complement v)
    A32.DataProcessing _ A32.MOV _ _ _ (A32.ShiftedImmediate (A32.Reg rm) A32.LSL 0) -> solve (depth - 1) (at - 4) rm
    A32.DataProcessing _ op _ _ (A32.Reg rn) (A32.Immediate v) | Just f <- arithmetic op -> do
      base <- if rn == 15 then pure (Produced (at + 8) Nothing) else solve (depth - 1) (at - 4) rn
      pure base {producedValue = f (producedValue base) v}
    A32.Load _ A32.Word False _ (A32.Reg 15) (A32.OffsetImmediate offset) A32.OffsetOnly -> do
      let literal = fromIntegral (toInteger at + 8 + toInteger offset)
      loaded <- E.wordAt elf literal
      pure (Produced loaded (Just literal))
    _ -> Nothing
   where
    plain v = Just (Produced v Nothing)
    arithmetic op = case op of
      A32.ADD -> Just (+)
      A32.SUB -> Just (-)
      A32.ORR -> Just (.|.)
      A32.BIC -> Just (\a b -> a .&. complement b)
      _ -> Nothing
  always (A32.Cond c) = c == 14

writes :: Int -> A32.Instruction -> Bool
writes register instruction = case instruction of
  A32.DataProcessing _ op _ (A32.Reg rd) _ _ -> rd == register && op `notElem` [A32.TST, A32.TEQ, A32.CMP, A32.CMN]
  A32.MoveWide _ (A32.Reg rd) _ -> rd == register
  A32.MoveTop _ (A32.Reg rd) _ -> rd == register
  A32.ReadStatus _ (A32.Reg rd) -> rd == register
  A32.ZeroExtend _ (A32.Reg rd) _ _ _ -> rd == register
  A32.Multiply _ (A32.Reg rd) _ _ _ -> rd == register
  A32.Compute _ destinations -> A32.Reg register `elem` destinations
  A32.Load _ width _ (A32.Reg rt) (A32.Reg rn) _ indexing ->
    rt == register || (width == A32.Dual && rt + 1 == register) || (indexing /= A32.OffsetOnly && rn == register)
  A32.Store _ _ _ (A32.Reg rn) _ indexing -> indexing /= A32.OffsetOnly && rn == register
  A32.LoadMultiple _ (A32.Reg rn) _ writeback registers -> A32.Reg register `elem` registers || (writeback && rn == register)
  A32.StoreMultiple _ (A32.Reg rn) _ writeback _ -> writeback && rn == register
  A32.WriteApplicationFlags _ _ -> False
  A32.Hint _ -> False
  _ -> True

condition :: A32.Instruction -> A32.Cond
condition instruction = case instruction of
  A32.DataProcessing c _ _ _ _ _ -> c
  A32.MoveWide c _ _ -> c
  A32.MoveTop c _ _ -> c
  A32.ReadStatus c _ -> c
  A32.ZeroExtend c _ _ _ _ -> c
  A32.Multiply c _ _ _ _ -> c
  A32.Compute c _ -> c
  A32.Load c _ _ _ _ _ _ -> c
  A32.Store c _ _ _ _ _ -> c
  A32.LoadMultiple c _ _ _ _ -> c
  A32.StoreMultiple c _ _ _ _ -> c
  _ -> A32.Cond 15

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""
