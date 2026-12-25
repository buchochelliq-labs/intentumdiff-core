"""Create the project every documentation image shows: a small shop with one uncommitted change.

Usage: python3 scripts/make_demo_shop.py NEW_DIRECTORY [BEFORE_IMAGE AFTER_IMAGE]

The same file is kept in intentumdiff-core at tools/record-demo/make_demo_shop.py, so the
terminal recordings and the editor captures show the same change.
"""
import pathlib
import shutil
import subprocess
import sys

root = pathlib.Path(sys.argv[1])
images = sys.argv[2:4]

BEFORE = {
    "shop/pricing.py": '''"""Prices, discounts and shipping."""


def total(items):
    """Add up the price of every item."""
    return sum(item.price for item in items)


def discount(amount, percent):
    """Take a percentage off an amount."""
    return amount * (100 - percent) / 100


def shipping(amount):
    """Large orders ship for free."""
    if amount > 50:
        return 0
    return 4.99
''',
    "shop/invoice.py": '''from shop.pricing import discount, shipping, total


def build_invoice(items, percent=0):
    amount = discount(total(items), percent)
    return {"amount": amount, "shipping": shipping(amount)}
''',
    "shop/basket.py": '''from shop import pricing


class Basket:
    def __init__(self, items):
        self.items = items

    def summary(self):
        return f"{len(self.items)} items, {pricing.total(self.items)}"
''',
    "shop/report.py": '''from shop.invoice import build_invoice


def monthly_report(orders):
    return [build_invoice(order.items) for order in orders]
''',
    "shop/labels.py": '''def order_label( number,customer ):
    return "#" + str( number )+" "+customer.name
''',
    "deploy.yaml": '''service:
  name: shop
  replicas: 3
database:
  host: orders.internal.example
''',
    "intentumdiff.yaml": '''protected:
  - language: yaml
    path: database.host
    severity: immutable
    description: The orders database is moved only by the platform team
''',
}

# `total` is renamed, `discount` takes a new parameter, free shipping starts earlier, one file is
# only reformatted, and a protected setting changes. No caller is updated.
AFTER = {
    "shop/pricing.py": '''"""Prices, discounts and shipping."""


def order_total(items):
    """Add up the price of every item."""
    return sum(item.price for item in items)


def discount(amount, percent, minimum):
    """Take a percentage off an amount."""
    return max(amount * (100 - percent) / 100, minimum)


def shipping(amount):
    """Large orders ship for free."""
    if amount >= 40:
        return 0
    return 4.99
''',
    "shop/labels.py": '''def order_label(number, customer):
    return "#" + str(number) + " " + customer.name
''',
    "deploy.yaml": '''service:
  name: shop
  replicas: 3
database:
  host: orders-new.internal.example
''',
}


def put(files):
    for name, text in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")


def git(*args):
    subprocess.run(["git", "-c", "user.name=Demo", "-c", "user.email=demo@example.com",
                    "-c", "commit.gpgsign=false", *args], cwd=root, check=True, capture_output=True)


root.mkdir(parents=True)
put(BEFORE)
if images:
    (root / "assets").mkdir()
    shutil.copy(images[0], root / "assets/banner.png")
git("init", "-q", "-b", "main")
git("add", ".")
git("commit", "-qm", "Shop")
put(AFTER)
if images:
    shutil.copy(images[1], root / "assets/banner.png")
