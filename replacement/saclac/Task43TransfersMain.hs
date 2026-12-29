{-# LANGUAGE OverloadedStrings #-}
-- | Binds the declared task-43 transfer rows to this link's driver stack inventory and renders their evidence.
--
-- A row names its site by function, instruction word and occurrence among that function's sites with that
-- word, sorted by offset; every such site needs a row, and a function with a computed branch is refused. When
-- `produce` collects the site's values, each must be the address of one of the row's targets; a row with
-- `loads_target` requires them. In a group of same-word sites whose rows declare different targets, at most
-- one row may bind a site whose values cannot be collected.
--
-- Evidence placeholders: {site} the site address; {literal} the one literal address every path loads;
-- {target:N} the address of owned target N; {slot:N} the one data word holding owned target N's address,
-- and {slot:N-K} that address less K; {slots:N} every data word holding it, joined by "/"; {join} the last
-- branch target before the site, where at least two paths meet and from which the code runs straight to it.
module Main (main) where

import qualified ArmElf as E
import Control.Monad (forM, forM_, unless, when)
import qualified Data.Aeson as J
import Data.Aeson ((.!=), (.:), (.:?), (.=))
import qualified Data.Aeson.Types as J
import Data.Bits (shiftL, (.&.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.List (intercalate, isPrefixOf, sortOn)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (readHex)
import Replacement.Saclac.Task43Transfers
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

main :: IO ()
main = getArgs >>= \args -> case args of
  ["bind", elfPath, inventoryPath, declarationPath, output] -> do
    (elf, sites) <- load elfPath inventoryPath
    rows <- decode declarationPath (J.withObject "transfer declaration" (\o -> o .: "sites" >>= mapM parseRow))
    bound <- either die pure (bind elf sites rows)
    L.writeFile output (J.encode bound)
  ["describe", elfPath, inventoryPath] -> do
    (elf, sites) <- load elfPath inventoryPath
    let functions = functionsOf elf
    forM_ sites $ \site -> putStrLn $ concat
      [ hex (siteAddress site), "\t", siteSymbol site, "\t", hex (siteWord site), "\tr", show (siteRegister site), "\t"
      , case M.findWithDefault [] (siteSymbol site) functions of
          [owner] -> maybe "unresolved" (intercalate ", " . map shown) (produce (E.wordAt elf) (codeOf elf owner) (siteAddress site) (siteRegister site))
          found -> show (length found) ++ " symbol rows" ]
  _ -> die "usage: task43-transfers bind ELF INVENTORY_JSON DECLARATION_JSON OUTPUT_JSON | task43-transfers describe ELF INVENTORY_JSON"
 where
  shown p = hex (producedValue p) ++ maybe "" (\at -> " (literal " ++ hex at ++ ")") (producedLiteral p)

load :: FilePath -> FilePath -> IO (E.Elf, [Site])
load elfPath inventoryPath = do
  elf <- either die pure . E.parseElf =<< B.readFile elfPath
  maybe (pure ()) (\address -> die ("Thumb code at " ++ hex address ++ ": the transfer table binds A32 words")) (E.thumbCode elf)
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

functionsOf :: E.Elf -> M.Map String [E.Symbol]
functionsOf elf = M.fromListWith (++) [(E.symbolName s, [s]) | s <- E.elfSymbols elf, E.symbolKind s == E.FunctionSymbol, E.symbolSize s > 0]

codeOf :: E.Elf -> E.Symbol -> Code
codeOf elf owner = codeFrom start
  [ (address, word)
  | address <- [start, start + 4 .. start + E.symbolSize owner - 4]
  , not (maybe False snd (M.lookupLE address mapping)), Just word <- [E.wordAt elf address] ]
 where
  start = E.symbolValue owner
  mapping = M.fromList [(E.symbolValue s, "$d" `isPrefixOf` E.symbolName s) | s <- E.elfSymbols elf, take 2 (E.symbolName s) `elem` ["$a", "$d"]]

bind :: E.Elf -> [Site] -> [Row] -> Either String [J.Value]
bind elf sites rows = do
  let functions = functionsOf elf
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
    let code = codeOf elf owner
        produced = produce (E.wordAt elf) code (siteAddress site) (siteRegister site)
        at = described ++ " occurrence " ++ show (rowOccurrence row) ++ " at " ++ hex (siteAddress site)
    case computedBranches code of
      branch : _ -> Left ("transfer table function " ++ rowSymbol row ++ " has a computed branch at " ++ hex branch)
      [] -> Right ()
    case produced of
      Just values | p : _ <- filter ((`notElem` targets) . producedValue) values ->
        Left (at ++ " loads " ++ hex (producedValue p) ++ ", which is none of its declared targets")
      Nothing | rowLoadsTarget row -> Left (at ++ " loads no value computable from the link, and the row requires one of its targets")
      _ -> Right ()
    evidence <- render elf functions code site produced row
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

render :: E.Elf -> M.Map String [E.Symbol] -> Code -> Site -> Maybe [Produced] -> Row -> Either String String
render elf functions code site produced row = go (rowEvidence row)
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
    ("literal", "") -> case S.toList . S.fromList . map producedLiteral <$> produced of
      Just [Just literal] -> Right (hex literal)
      _ -> explain name "the site's paths do not all load one literal"
    ("join", "") -> either (explain name) (Right . hex) (joinPoint code (siteAddress site))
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
  slots address =
    [ E.sectionAddress section + fromIntegral offset
    | section <- E.elfSections elf, E.sectionAllocated section, not (E.sectionExecutable section), E.sectionType section == 1
    , let bytes = B.take (fromIntegral (E.sectionSize section)) (B.drop (fromIntegral (E.sectionOffset section)) (E.elfBytes elf))
    , offset <- [0, 4 .. B.length bytes - 4], (E.sectionAddress section + fromIntegral offset) .&. 3 == 0
    , sum [fromIntegral (B.index bytes (offset + n)) `shiftL` (8 * n) | n <- [0 .. 3]] == address ]
  number ('0' : 'x' : digits) | [(n, "")] <- readHex digits = Just n
  number digits = readMaybe digits
