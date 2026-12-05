{-# LANGUAGE OverloadedStrings #-}
-- | Binds the declared task-43 transfer rows to this link's driver stack inventory and renders their evidence.
--
-- A row names its site by function, instruction word and occurrence among that function's sites with that
-- word, sorted by offset; every such site needs a row. A site's loaded values are collected back from the
-- site over every incoming path in its function, through literal loads, moves and immediate arithmetic.
-- When they can be collected, each must be the address of one of the row's targets; a row with
-- `loads_target` requires them. In a group of same-word sites whose rows declare different targets, at most
-- one row may bind a site whose values cannot be collected.
--
-- Evidence placeholders: {site} the site address; {literal} the one literal address every path loads;
-- {target:N} the address of owned target N; {slot:N} the one data word holding owned target N's address,
-- and {slot:N-K} that address less K; {slots:N} every data word holding it, joined by "/"; {join} the last
-- branch target before the site, where at least two paths meet and from which the code runs straight to it.
module Main (main) where

import qualified A32
import qualified ArmElf as E
import Control.Monad (forM, forM_, unless, when)
import Control.Monad.Trans.Class (lift)
import Control.Monad.Trans.State.Strict (StateT, evalStateT, get, put)
import qualified Data.Aeson as J
import Data.Aeson ((.!=), (.:), (.:?), (.=))
import qualified Data.Aeson.Types as J
import Data.Bits (complement, shiftL, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.List (intercalate, isPrefixOf, sortOn)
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
data Produced = Produced {producedValue :: Word32, producedLiteral :: Maybe Word32} deriving (Eq, Ord)

-- | A function's A32 instructions, outside `$d` data, and the in-function sources of each direct branch target.
data Code = Code {codeStart :: Word32, codeInstructions :: M.Map Word32 A32.Instruction, codeBranchesTo :: M.Map Word32 [Word32]}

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
          [owner] -> maybe "unresolved" (intercalate ", " . map shown) (produce elf (codeOf elf owner) site)
          found -> show (length found) ++ " symbol rows" ]
  _ -> die "usage: task43-transfers bind ELF INVENTORY_JSON DECLARATION_JSON OUTPUT_JSON | task43-transfers describe ELF INVENTORY_JSON"
 where
  shown p = hex (producedValue p) ++ maybe "" (\at -> " (literal " ++ hex at ++ ")") (producedLiteral p)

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

functionsOf :: E.Elf -> M.Map String [E.Symbol]
functionsOf elf = M.fromListWith (++) [(E.symbolName s, [s]) | s <- E.elfSymbols elf, E.symbolKind s == E.FunctionSymbol, E.symbolSize s > 0]

codeOf :: E.Elf -> E.Symbol -> Code
codeOf elf owner = Code start instructions branches
 where
  start = E.symbolValue owner
  mapping = M.fromList [(E.symbolValue s, "$d" `isPrefixOf` E.symbolName s) | s <- E.elfSymbols elf, take 2 (E.symbolName s) `elem` ["$a", "$d"]]
  instructions = M.fromList
    [ (address, A32.decode address word)
    | address <- [start, start + 4 .. start + E.symbolSize owner - 4]
    , not (maybe False snd (M.lookupLE address mapping)), Just word <- [E.wordAt elf address] ]
  branches = M.fromListWith (flip (++))
    [ (target, [address]) | (address, A32.Branch _ False target) <- M.toList instructions, M.member target instructions ]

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
        produced = produce elf code site
        at = described ++ " occurrence " ++ show (rowOccurrence row) ++ " at " ++ hex (siteAddress site)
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

-- | The last branch target at or before the site, when at least two paths reach it and every instruction from it
-- to the site falls through.
joinPoint :: Code -> Word32 -> Either String Word32
joinPoint code site = case [target | target <- M.keys (codeBranchesTo code), target <= site] of
  [] -> Left "no branch target precedes the site"
  targets -> do
    let point = maximum targets
        between = [M.lookup address (codeInstructions code) | address <- [point, point + 4 .. site - 4], point < site]
    when (length (predecessors code point) < 2) (Left (hex point ++ " has one incoming path"))
    unless (all (maybe False fallsThrough) between) (Left ("the code from " ++ hex point ++ " does not run straight to the site"))
    pure point

predecessors :: Code -> Word32 -> [Word32]
predecessors code pc =
  [pc - 4 | pc /= codeStart code, Just instruction <- [M.lookup (pc - 4) (codeInstructions code)], fallsThrough instruction]
    ++ M.findWithDefault [] pc (codeBranchesTo code)

fallsThrough :: A32.Instruction -> Bool
fallsThrough instruction = case instruction of
  A32.Branch cond False _ -> not (always cond)
  A32.BranchExchange cond False _ -> not (always cond)
  A32.LoadMultiple cond _ _ _ registers | A32.Reg 15 `elem` registers -> not (always cond)
  A32.Load cond _ _ (A32.Reg 15) _ _ _ -> not (always cond)
  A32.DataProcessing cond op _ (A32.Reg 15) _ _ | op `notElem` [A32.TST, A32.TEQ, A32.CMP, A32.CMN] -> not (always cond)
  _ -> True

-- | Every value the site's transfer register can hold, collected over every incoming path within its function.
-- A conditional write splits the path into one where its condition held and one where it did not; later
-- conditional instructions under the same flags follow that outcome. `Nothing` when a path reaches the
-- function entry or an instruction whose effect on the register is not tracked, or when the walk exceeds its
-- budget.
produce :: E.Elf -> Code -> Site -> Maybe [Produced]
produce elf code site = case evalStateT (before S.empty Nothing (siteAddress site) (siteRegister site)) (4096 :: Int) of
  Just values@(_ : _) -> Just (S.toList (S.fromList values))
  _ -> Nothing
 where
  before :: S.Set (Word32, Int, Maybe (A32.Cond, Bool)) -> Maybe (A32.Cond, Bool) -> Word32 -> Int -> StateT Int Maybe [Produced]
  before seen assumed pc register
    | S.member (pc, register, assumed) seen = pure []
    | otherwise = do
        fuel <- get
        when (fuel <= 0) (lift Nothing)
        put (fuel - 1)
        case predecessors code pc of
          [] -> lift Nothing
          sources -> concat <$> mapM (after (S.insert (pc, register, assumed) seen) assumed register) sources
  after seen assumed register at = case instruction of
    A32.Branch _ True _ | clobbered -> lift Nothing
    A32.BranchExchange _ True _ | clobbered -> lift Nothing
    _ | not (writes register instruction) -> before seen (earlier assumed) at register
      | always cond -> value seen (earlier assumed) at instruction
      | otherwise -> case decided of
          Just True -> value seen (earlier assumed) at instruction
          Just False -> before seen (earlier assumed) at register
          Nothing -> (++) <$> value seen (earlier (Just (cond, True))) at instruction <*> before seen (earlier (Just (cond, False))) at register
   where
    instruction = codeInstructions code M.! at
    cond = condition instruction
    clobbered = register < 4 || register == 12 || register == 14
    decided = case assumed of
      Just (known, held) | known == cond -> Just held
                         | known == A32.negateCond cond -> Just (not held)
      _ -> Nothing
    earlier outcome = if setsFlags instruction then Nothing else outcome
  value seen assumed at instruction = case instruction of
    A32.MoveWide _ _ v -> pure [plain v]
    A32.MoveTop _ (A32.Reg rd) v -> map (\low -> low {producedValue = (v `shiftL` 16) .|. (producedValue low .&. 0xffff)}) <$> before seen assumed at rd
    A32.DataProcessing _ A32.MOV _ _ _ (A32.Immediate v) -> pure [plain v]
    A32.DataProcessing _ A32.MVN _ _ _ (A32.Immediate v) -> pure [plain (complement v)]
    A32.DataProcessing _ A32.MOV _ _ _ (A32.ShiftedImmediate (A32.Reg rm) A32.LSL 0) -> before seen assumed at rm
    A32.DataProcessing _ op _ _ (A32.Reg rn) (A32.Immediate v) | Just f <- arithmetic op -> do
      bases <- if rn == 15 then pure [plain (at + 8)] else before seen assumed at rn
      pure [base {producedValue = f (producedValue base) v} | base <- bases]
    A32.Load _ A32.Word False _ (A32.Reg 15) (A32.OffsetImmediate offset) A32.OffsetOnly -> do
      let literal = fromIntegral (toInteger at + 8 + toInteger offset)
      loaded <- lift (E.wordAt elf literal)
      pure [Produced loaded (Just literal)]
    _ -> lift Nothing
  plain v = Produced v Nothing
  arithmetic op = case op of
    A32.ADD -> Just (+)
    A32.SUB -> Just (-)
    A32.ORR -> Just (.|.)
    A32.BIC -> Just (\a b -> a .&. complement b)
    _ -> Nothing

always :: A32.Cond -> Bool
always (A32.Cond c) = c == 14

setsFlags :: A32.Instruction -> Bool
setsFlags instruction = case instruction of
  A32.DataProcessing _ _ flags _ _ _ -> flags
  A32.WriteApplicationFlags _ _ -> True
  A32.Branch _ link _ -> link
  A32.BranchExchange _ link _ -> link
  A32.Compute {} -> True
  A32.Multiply {} -> True
  A32.Rejected _ -> True
  _ -> False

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
  A32.Branch {} -> False
  A32.BranchExchange {} -> False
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
